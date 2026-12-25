//! Tiny PE/COFF linker: x64 or arm64 COFF objects + `ar` archives (incl. short-format import libraries)
//! plus synthesized import tables -> Windows console EXE (ASLR/HIGHENTROPYVA/NXCOMPAT, base
//! relocations, `.pdata` sorted, TLS directory from `_tls_used`). Pure and deterministic: the
//! TimeDateStamp is a hash of the image, like `/Brepro`. See DESIGN.md "Linker PE/COFF".

use crate::{aarch64, Input};
use object::read::archive::ArchiveFile;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// A system DLL and the functions to import from it (alternative to a real import library).
pub struct ImportLib {
    pub dll: String,
    pub symbols: Vec<String>,
    pub data: Vec<String>,
}

pub struct Dll<'a> {
    pub name: &'a str,
    pub exports: &'a [&'a str],
}

const EXE_IMAGE_BASE: u64 = 0x1_4000_0000;
const DLL_IMAGE_BASE: u64 = 0x1_8000_0000;
const IS_DLL: u16 = 0x2000;
const EXPORT_DIRECTORY_SIZE: u32 = 40;
const SEC_ALIGN: u32 = 0x1000;
const FILE_ALIGN: u32 = 0x200;
const STACK_RESERVE: u64 = 16 << 20; // like zig's -STACK:16777216 (deep recursion -> panic, not crash)
const EXTERNAL: u8 = 2;
const WEAK: u8 = 105;
const AUX: u8 = 0xFF;

fn r16(d: &[u8], o: usize) -> Result<u16, String> {
    d.get(o..o + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| "truncated COFF".to_string())
}
fn r32(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| "truncated COFF".to_string())
}
fn cstr(d: &[u8], o: usize) -> String {
    let s = d.get(o..).unwrap_or(&[]);
    let e = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..e]).into_owned()
}
fn align(v: u64, a: u64) -> u64 {
    v.div_ceil(a.max(1)) * a.max(1)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Grp {
    Text,
    Rdata,
    Data,
    Bss,
    Pdata,
    Xdata,
    Crt,
    Tls,
}

struct Sym {
    name: String,
    value: u32,
    sec: i16,
    class: u8,
    aux: [u8; 18],
}

struct Sec {
    name: String,
    chars: u32,
    data: Vec<u8>,
    size: usize,
    relocs: Vec<(u32, u32, u16)>, // (offset, symbol index, type)
    sel: u8,                      // COMDAT selection (0 = not COMDAT)
    assoc: usize,                 // 1-based parent section for selection 5
    leader: Option<String>,
    keep: bool,
    grp: Option<Grp>,
}

struct Obj {
    name: String,
    machine: u16,
    secs: Vec<Sec>,
    syms: Vec<Sym>,
}

fn read_syms(d: &[u8]) -> Result<Vec<Sym>, String> {
    let sp = r32(d, 8)? as usize;
    let n = r32(d, 12)? as usize;
    let st = sp + 18 * n;
    let mut v = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let o = sp + 18 * i;
        let raw = d.get(o..o + 18).ok_or("truncated COFF symbol table")?;
        let name = if raw[..4] == [0; 4] {
            cstr(d, st + r32(raw, 4)? as usize)
        } else {
            let e = raw[..8].iter().position(|&b| b == 0).unwrap_or(8);
            String::from_utf8_lossy(&raw[..e]).into_owned()
        };
        let naux = raw[17] as usize;
        let mut aux = [0u8; 18];
        if naux > 0 {
            aux.copy_from_slice(d.get(o + 18..o + 36).ok_or("truncated COFF aux symbol")?);
        }
        v.push(Sym {
            name,
            value: r32(raw, 8)?,
            sec: r16(raw, 12)? as i16,
            class: raw[16],
            aux,
        });
        for _ in 0..naux {
            v.push(Sym {
                name: String::new(),
                value: 0,
                sec: 0,
                class: AUX,
                aux: [0; 18],
            });
        }
        i += 1 + naux;
    }
    if v.len() != n {
        return Err("COFF symbol table overruns".into());
    }
    Ok(v)
}

fn classify(name: &str, chars: u32) -> Result<Option<Grp>, String> {
    let base = name.split('$').next().unwrap_or("");
    if chars & 0x800 != 0
        || base.starts_with(".debug")
        || matches!(
            base,
            ".drectve" | ".sxdata" | ".llvm_addrsig" | ".gfids" | ".giats" | ".gljmp" | ".gehcont"
        )
    {
        return Ok(None);
    }
    Ok(Some(match base {
        ".text" => Grp::Text,
        ".rdata" => Grp::Rdata,
        ".data" => Grp::Data,
        ".bss" => Grp::Bss,
        ".pdata" => Grp::Pdata,
        ".xdata" => Grp::Xdata,
        ".CRT" => Grp::Crt,
        ".tls" => Grp::Tls,
        ".ctors" | ".dtors" => {
            return Err(format!(
                "section `{name}` (gcc-style constructors) is not supported; use zig or -fuse-init-array"
            ))
        }
        ".idata" | ".edata" | ".rsrc" => {
            return Err(format!(
                "section `{name}` (long-format import library / resources) is not supported"
            ))
        }
        _ if chars & 0x20 != 0 => Grp::Text,
        _ if chars & 0x80 != 0 => Grp::Bss,
        _ if chars & 0x8000_0000 != 0 => Grp::Data,
        _ => Grp::Rdata,
    }))
}

const X64: u16 = 0x8664;
const ARM64: u16 = 0xAA64;
const ARM64_INSTRUCTION: u16 = 0x100;

fn as_x64_data_relocation(arm64: u16) -> u16 {
    match arm64 {
        0 => 0,
        1 => 2,
        2 => 3,
        8 => 11,
        13 => 10,
        14 => 1,
        17 => 4,
        instruction => ARM64_INSTRUCTION + instruction,
    }
}

fn parse_obj(name: &str, d: &[u8]) -> Result<Obj, String> {
    let machine = r16(d, 0)?;
    if machine == 0 && r16(d, 2)? == 0xFFFF {
        return Err(format!("{name}: COFF bigobj is not supported"));
    }
    if !matches!(machine, X64 | ARM64) {
        return Err(format!("{name}: not an x64 or arm64 COFF object"));
    }
    let nsec = r16(d, 2)? as usize;
    let opt = r16(d, 16)? as usize;
    let syms = read_syms(d)?;
    let st = r32(d, 8)? as usize + 18 * syms.len();
    let mut secs = Vec::with_capacity(nsec);
    for i in 0..nsec {
        let h = 20 + opt + 40 * i;
        let raw = d.get(h..h + 40).ok_or("truncated COFF section table")?;
        let mut nm = if raw[..1] == *b"/" {
            let off: usize = cstr(raw, 1).parse().map_err(|_| "bad section name")?;
            cstr(d, st + off)
        } else {
            cstr(&raw[..8], 0)
        };
        if nm.is_empty() {
            nm = "?".into();
        }
        let chars = r32(raw, 36)?;
        let size = r32(raw, 16)? as usize;
        let ptr = r32(raw, 20)? as usize;
        let data = if chars & 0x80 != 0 || size == 0 {
            vec![]
        } else {
            d.get(ptr..ptr + size)
                .ok_or_else(|| format!("{name}: section {nm} data out of range"))?
                .to_vec()
        };
        let (rp, mut nr) = (r32(raw, 24)? as usize, r16(raw, 32)? as usize);
        let mut first = 0;
        if chars & 0x0100_0000 != 0 && nr == 0xFFFF {
            nr = r32(d, rp)? as usize; // extended count lives in the first record
            first = 1;
        }
        let mut relocs = Vec::with_capacity(nr);
        for k in first..nr {
            let o = rp + 10 * k;
            let ty = r16(d, o + 8)?;
            let ty = if machine == ARM64 {
                as_x64_data_relocation(ty)
            } else {
                ty
            };
            relocs.push((r32(d, o)?, r32(d, o + 4)?, ty));
        }
        let grp = classify(&nm, chars).map_err(|e| format!("{name}: {e}"))?;
        secs.push(Sec {
            name: nm,
            chars,
            data,
            size,
            relocs,
            sel: 0,
            assoc: 0,
            leader: None,
            keep: grp.is_some(),
            grp,
        });
    }
    for i in 0..syms.len() {
        let s = &syms[i];
        if s.class == 3
            && s.sec > 0
            && s.value == 0
            && syms.get(i + 1).is_some_and(|a| a.class == AUX)
        {
            let sec = secs
                .get_mut(s.sec as usize - 1)
                .ok_or_else(|| format!("{name}: bad section number"))?;
            if sec.chars & 0x1000 != 0 && sec.sel == 0 {
                sec.sel = s.aux[14];
                sec.assoc = u16::from_le_bytes([s.aux[12], s.aux[13]]) as usize;
            }
        }
    }
    for s in &syms {
        if s.class == EXTERNAL && s.sec > 0 {
            if let Some(sec) = secs.get_mut(s.sec as usize - 1) {
                if sec.sel != 0 && sec.leader.is_none() {
                    sec.leader = Some(s.name.clone());
                }
            }
        }
    }
    Ok(Obj {
        name: name.to_string(),
        machine,
        secs,
        syms,
    })
}

#[derive(Clone)]
struct Imp {
    dll: String,
    name: String, // import name (empty with `ord`)
    sym: String,  // linker symbol (`__imp_<sym>` and the thunk `<sym>`)
    hint: u16,
    ord: Option<u16>,
    is_data: bool,
}

enum Member {
    Obj(String, Vec<u8>),
    Imp(Imp),
}

fn parse_short_import(d: &[u8]) -> Result<Imp, String> {
    let ord = r16(d, 16)?;
    let flags = r16(d, 18)?;
    let sym = cstr(d, 20);
    let dll = cstr(d, 20 + sym.len() + 1);
    let mut name = sym.clone();
    match (flags >> 2) & 7 {
        0 => {}
        1 => {}
        2 => name = name.trim_start_matches(['?', '@', '_']).to_string(),
        _ => {
            name = name.trim_start_matches(['?', '@', '_']).to_string();
            if let Some(i) = name.find('@') {
                name.truncate(i);
            }
        }
    }
    let by_ord = (flags >> 2) & 7 == 0;
    Ok(Imp {
        dll,
        name: if by_ord { String::new() } else { name },
        sym,
        hint: if by_ord { 0 } else { ord },
        ord: by_ord.then_some(ord),
        is_data: flags & 3 == 1,
    })
}

fn is_short_import(d: &[u8]) -> bool {
    d.len() >= 20 && d[..4] == [0, 0, 0xFF, 0xFF]
}

#[derive(Clone)]
enum Def {
    Obj(usize, usize),
    Imp(usize, bool), // (import, is `__imp_` slot)
}

#[derive(Clone, Debug)]
enum Target {
    Sec(usize, usize, u32),
    Abs(u64),
    Imp(usize, bool),
    Common(String),
    ImageBase,
    /// gcc's `__CTOR_LIST__` (+0) / `__DTOR_LIST__` (+16): empty tables {0, 0} in .rdata.
    List(u8),
}

#[derive(Default)]
struct L {
    objs: Vec<Obj>,
    defs: HashMap<String, Def>,
    commons: BTreeMap<String, u32>,
    weak: HashMap<String, (usize, usize)>,
    comdats: HashMap<String, (usize, usize)>,
    alt: HashMap<String, String>,
    needed: VecDeque<String>,
    archs: Vec<Vec<Member>>,
    loaded: Vec<Vec<bool>>,
    aindex: HashMap<String, (usize, usize)>,
    imps: Vec<Imp>,
    imp_used: Vec<bool>,
    thunk_used: Vec<bool>,
    targets: Vec<Vec<Vec<Target>>>,
    unresolved: BTreeSet<String>,
}

impl L {
    fn add_input(&mut self, inp: &Input) -> Result<(), String> {
        let d = &inp.data;
        if d.starts_with(b"!<arch>\n") {
            let ar = ArchiveFile::parse(&d[..]).map_err(|e| format!("{}: {e}", inp.name))?;
            let mut mem = vec![];
            for m in ar.members() {
                let m = m.map_err(|e| format!("{}: {e}", inp.name))?;
                let data = m.data(&d[..]).map_err(|e| format!("{}: {e}", inp.name))?;
                let nm = format!("{}({})", inp.name, String::from_utf8_lossy(m.name()));
                if is_short_import(data) {
                    mem.push(Member::Imp(parse_short_import(data)?));
                } else if data.len() >= 20 && matches!(r16(data, 0)?, X64 | ARM64) {
                    mem.push(Member::Obj(nm, data.to_vec()));
                }
            }
            self.add_archive(mem)
        } else if is_short_import(d) {
            self.add_archive(vec![Member::Imp(parse_short_import(d)?)])
        } else {
            let o = parse_obj(&inp.name, d)?;
            self.add_obj(o)
        }
    }

    fn add_archive(&mut self, mem: Vec<Member>) -> Result<(), String> {
        let ai = self.archs.len();
        for (mi, m) in mem.iter().enumerate() {
            let names: Vec<String> = match m {
                Member::Imp(i) if i.is_data => vec![format!("__imp_{}", i.sym)],
                Member::Imp(i) => vec![i.sym.clone(), format!("__imp_{}", i.sym)],
                Member::Obj(_, d) => read_syms(d)?
                    .into_iter()
                    .filter(|s| {
                        // weak externals count: llvm-ar indexes them (compiler_rt, .def aliases)
                        (s.class == EXTERNAL && (s.sec != 0 || s.value > 0)) || s.class == WEAK
                    })
                    .map(|s| s.name)
                    .collect(),
            };
            for n in names {
                self.aindex.entry(n).or_insert((ai, mi));
            }
        }
        self.loaded.push(vec![false; mem.len()]);
        self.archs.push(mem);
        Ok(())
    }

    fn load_member(&mut self, ai: usize, mi: usize) -> Result<(), String> {
        if self.loaded[ai][mi] {
            return Ok(());
        }
        self.loaded[ai][mi] = true;
        match &self.archs[ai][mi] {
            Member::Imp(i) => {
                let k = self.imps.len();
                self.defs.insert(i.sym.clone(), Def::Imp(k, false));
                self.defs
                    .insert(format!("__imp_{}", i.sym), Def::Imp(k, true));
                self.imps.push(i.clone());
                self.imp_used.push(false);
                self.thunk_used.push(false);
                Ok(())
            }
            Member::Obj(n, d) => {
                let o = parse_obj(n, d)?;
                self.add_obj(o)
            }
        }
    }

    fn add_obj(&mut self, mut o: Obj) -> Result<(), String> {
        let oi = self.objs.len();
        if self
            .objs
            .first()
            .is_some_and(|first| first.machine != o.machine)
        {
            return Err(format!("{}: objects for different processors", o.name));
        }
        // COMDAT: first copy wins (LARGEST: the bigger one); losers are dropped.
        for si in 0..o.secs.len() {
            let (sel, size) = (o.secs[si].sel, o.secs[si].size);
            let Some(key) = o.secs[si].leader.clone().filter(|_| sel != 0 && sel != 5) else {
                continue;
            };
            let Some(&(po, ps)) = self.comdats.get(&key) else {
                self.comdats.insert(key, (oi, si));
                continue;
            };
            let old = &mut self.objs[po].secs[ps];
            match sel {
                1 => return Err(format!("duplicate symbol: {key} ({})", o.name)),
                3 if old.size != size => return Err(format!("COMDAT size mismatch: {key}")),
                4 if old.data != o.secs[si].data => {
                    return Err(format!("COMDAT contents differ: {key}"))
                }
                6 if size > old.size => {
                    old.keep = false;
                    self.comdats.insert(key, (oi, si));
                }
                _ => o.secs[si].keep = false,
            }
        }
        for s in &o.secs {
            if s.name == ".drectve" {
                for tok in String::from_utf8_lossy(&s.data).split_whitespace() {
                    let l = tok.to_ascii_lowercase();
                    if let Some(v) = l
                        .strip_prefix("-alternatename:")
                        .or_else(|| l.strip_prefix("/alternatename:"))
                    {
                        let v = &tok[tok.len() - v.len()..];
                        if let Some((a, b)) = v.split_once('=') {
                            self.alt.entry(a.to_string()).or_insert(b.to_string());
                        }
                    }
                }
            }
        }
        for (i, s) in o.syms.iter().enumerate() {
            match (s.class, s.sec) {
                (EXTERNAL, n) if n > 0 || n == -1 => {
                    if n > 0 && !o.secs[n as usize - 1].keep {
                        continue;
                    }
                    match self.defs.get(&s.name).cloned() {
                        Some(Def::Obj(po, ps)) => {
                            let psec = self.objs[po].syms[ps].sec;
                            // a dropped COMDAT copy (LARGEST) may be replaced, anything else is a clash
                            if psec > 0 && !self.objs[po].secs[psec as usize - 1].keep {
                                self.defs.insert(s.name.clone(), Def::Obj(oi, i));
                            } else {
                                return Err(format!("duplicate symbol: {} ({})", s.name, o.name));
                            }
                        }
                        Some(Def::Imp(..)) => {
                            return Err(format!("duplicate symbol: {} ({})", s.name, o.name))
                        }
                        None => {
                            self.commons.remove(&s.name);
                            self.defs.insert(s.name.clone(), Def::Obj(oi, i));
                        }
                    }
                }
                (EXTERNAL, 0) if s.value > 0 => {
                    if !self.defs.contains_key(&s.name) {
                        let c = self.commons.entry(s.name.clone()).or_insert(0);
                        *c = (*c).max(s.value);
                    }
                }
                (EXTERNAL, 0) => self.needed.push_back(s.name.clone()),
                (WEAK, _) => {
                    let tag = u32::from_le_bytes([s.aux[0], s.aux[1], s.aux[2], s.aux[3]]);
                    self.weak
                        .entry(s.name.clone())
                        .or_insert((oi, tag as usize));
                }
                _ => {}
            }
        }
        self.objs.push(o);
        Ok(())
    }

    fn pull(&mut self) -> Result<(), String> {
        while let Some(n) = self.needed.pop_front() {
            if self.defs.contains_key(&n) || self.commons.contains_key(&n) {
                continue;
            }
            if let Some(&(ai, mi)) = self.aindex.get(&n) {
                self.load_member(ai, mi)?;
            } else if let Some(a) = self.alt.get(&n).cloned() {
                self.needed.push_back(a);
            }
        }
        Ok(())
    }

    fn lookup(&mut self, n: &str, depth: u8) -> Result<Option<Target>, String> {
        if let Some(d) = self.defs.get(n).cloned() {
            return Ok(Some(match d {
                Def::Obj(o, s) => self.sym_target(o, s),
                Def::Imp(k, is_imp) => {
                    self.imp_used[k] = true;
                    self.thunk_used[k] |= !is_imp;
                    Target::Imp(k, is_imp)
                }
            }));
        }
        if self.commons.contains_key(n) {
            return Ok(Some(Target::Common(n.to_string())));
        }
        if let Some(&(o, t)) = self.weak.get(n) {
            return self.resolve(o, t, depth + 1).map(Some);
        }
        if depth < 8 {
            if let Some(a) = self.alt.get(n).cloned() {
                return self.lookup(&a, depth + 1);
            }
        }
        Ok(match n {
            "__ImageBase" | "__image_base__" => Some(Target::ImageBase),
            "__CTOR_LIST__" => Some(Target::List(0)),
            "__DTOR_LIST__" => Some(Target::List(16)),
            _ => None,
        })
    }

    fn sym_target(&self, o: usize, s: usize) -> Target {
        let sym = &self.objs[o].syms[s];
        if sym.sec == -1 {
            Target::Abs(sym.value as u64)
        } else {
            Target::Sec(o, sym.sec as usize - 1, sym.value)
        }
    }

    /// Err(description) for an unresolved/unsupported reference.
    fn resolve(&mut self, o: usize, s: usize, depth: u8) -> Result<Target, String> {
        if depth > 8 {
            return Err("weak alias loop".into());
        }
        let sym = self.objs[o].syms.get(s).ok_or("bad symbol index")?;
        let (class, sec, name) = (sym.class, sym.sec, sym.name.clone());
        match class {
            EXTERNAL | WEAK => {
                if let Some(t) = self.lookup(&name, depth)? {
                    return Ok(t);
                }
                if class == WEAK {
                    let a = &self.objs[o].syms[s].aux;
                    let tag = u32::from_le_bytes([a[0], a[1], a[2], a[3]]) as usize;
                    return self.resolve(o, tag, depth + 1);
                }
                Err(name)
            }
            3 | 6 if sec > 0 => {
                if self.objs[o].secs[sec as usize - 1].keep {
                    Ok(self.sym_target(o, s))
                } else {
                    Err(format!(
                        "{name} (in a discarded section of {})",
                        self.objs[o].name
                    ))
                }
            }
            3 | 6 if sec == -1 => Ok(self.sym_target(o, s)),
            _ => Err(format!("{name} (unsupported symbol class {class})")),
        }
    }
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn put64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}

struct Out {
    name: &'static str,
    chars: u32,
    rva: u32,
    vsize: u32,
    raw: Vec<u8>,
}

/// Links COFF `inputs` (objects and archives; archives are searched lazily for undefined
/// symbols, in order) plus the synthesized `libs` into a console EXE whose entry point is
/// the symbol `entry` (e.g. `mainCRTStartup`).
pub fn link_pe(inputs: &[Input], entry: &str, libs: &[ImportLib]) -> Result<Vec<u8>, String> {
    link(inputs, entry, libs, None)
}

pub fn link_dll(
    inputs: &[Input],
    entry: &str,
    libs: &[ImportLib],
    dll: Dll,
) -> Result<Vec<u8>, String> {
    link(inputs, entry, libs, Some(dll))
}

fn link(
    inputs: &[Input],
    entry: &str,
    libs: &[ImportLib],
    dll: Option<Dll>,
) -> Result<Vec<u8>, String> {
    let mut l = L::default();
    l.needed.push_back(entry.to_string());
    let mut exports = dll.as_ref().map_or(vec![], |d| d.exports.to_vec());
    exports.sort_unstable();
    exports.dedup();
    l.needed.extend(exports.iter().map(|e| e.to_string()));
    for i in inputs {
        l.add_input(i)?;
    }
    let synth: Vec<Member> = libs
        .iter()
        .flat_map(|lib| {
            let functions = lib.symbols.iter().map(|s| (s, false));
            let all = functions.chain(lib.data.iter().map(|s| (s, true)));
            all.map(|(s, is_data)| {
                Member::Imp(Imp {
                    dll: lib.dll.clone(),
                    name: s.clone(),
                    sym: s.clone(),
                    hint: 0,
                    ord: None,
                    is_data,
                })
            })
        })
        .collect();
    l.add_archive(synth)?;
    l.pull()?;
    finish(l, entry, dll.map(|d| (d.name, exports)))
}

struct ExportTable {
    functions: u32,
    names: u32,
    ordinals: u32,
    dll_name: u32,
    symbol_names: Vec<u32>,
    size: u32,
}

impl ExportTable {
    fn layout(dll_name: &str, exports: &[&str]) -> ExportTable {
        let count = exports.len() as u32;
        let functions = EXPORT_DIRECTORY_SIZE;
        let names = functions + 4 * count;
        let ordinals = names + 4 * count;
        let dll_name_at = ordinals + 2 * count;
        let mut end = dll_name_at + dll_name.len() as u32 + 1;
        let mut symbol_names = vec![];
        for e in exports {
            symbol_names.push(end);
            end += e.len() as u32 + 1;
        }
        ExportTable {
            functions,
            names,
            ordinals,
            dll_name: dll_name_at,
            symbol_names,
            size: end,
        }
    }

    fn bytes(&self, at: u32, dll_name: &str, exports: &[&str], addresses: &[u32]) -> Vec<u8> {
        let mut out = vec![];
        let count = exports.len() as u32;
        let first_ordinal = 1;
        for v in [
            0,
            0,
            0,
            at + self.dll_name,
            first_ordinal,
            count,
            count,
            at + self.functions,
            at + self.names,
            at + self.ordinals,
        ] {
            put32(&mut out, v);
        }
        addresses.iter().for_each(|a| put32(&mut out, *a));
        self.symbol_names
            .iter()
            .for_each(|n| put32(&mut out, at + n));
        (0..count).for_each(|i| put16(&mut out, i as u16));
        for name in std::iter::once(&dll_name).chain(exports) {
            out.extend_from_slice(name.as_bytes());
            out.push(0);
        }
        out
    }
}

/// Drops sections nothing reaches (like lld's `--gc-sections`). Roots: the entry point, `_tls_used`,
/// every `.CRT$*` / `.tls*` section, and `.pdata` naming several functions (object-wide tables).
/// Associative COMDATs and a per-function `.pdata$f` live and die with their function; the unwind
/// table of a function never keeps it alive the other way round.
/// Imports only dead code used are dropped too.
/// shortcut: granularity is the section, so an object built without `-ffunction-sections` is kept whole;
/// upgrade by splitting `.pdata` entries per function.
fn gc_sections(l: &mut L, roots: &[Target]) {
    let mut live: Vec<Vec<bool>> = l.objs.iter().map(|o| vec![false; o.secs.len()]).collect();
    let mut work: Vec<(usize, usize)> = vec![];
    // `.pdata` section -> the one function it unwinds (a section naming several functions, like an
    // object-wide `.pdata`, or none stays a root: dropping part of it would need entry splitting).
    let mut pdata_fn: Vec<Vec<Option<(usize, usize)>>> = vec![];
    for (oi, o) in l.objs.iter().enumerate() {
        let mut v = vec![];
        for (si, s) in o.secs.iter().enumerate() {
            let mut fns = std::collections::BTreeSet::new();
            if s.keep && s.grp == Some(Grp::Pdata) {
                for t in &l.targets[oi][si] {
                    if let Target::Sec(o2, s2, _) = t {
                        if l.objs[*o2].secs[*s2].grp == Some(Grp::Text) {
                            fns.insert((*o2, *s2));
                        }
                    }
                }
            }
            v.push(match (fns.len(), fns.first()) {
                (1, Some(f)) => Some(*f),
                _ => None,
            });
        }
        pdata_fn.push(v);
    }
    let mark = |live: &mut Vec<Vec<bool>>, work: &mut Vec<(usize, usize)>, o: usize, s: usize| {
        if !live[o][s] {
            live[o][s] = true;
            work.push((o, s));
        }
    };
    for t in roots {
        if let Target::Sec(o, s, _) = t {
            mark(&mut live, &mut work, *o, *s);
        }
    }
    for (oi, o) in l.objs.iter().enumerate() {
        for (si, s) in o.secs.iter().enumerate() {
            let assoc = s.sel == 5 && s.assoc > 0;
            let root = match s.grp {
                Some(Grp::Crt | Grp::Tls) => !assoc,
                Some(Grp::Pdata) => pdata_fn[oi][si].is_none(),
                _ => false,
            };
            if s.keep && root {
                mark(&mut live, &mut work, oi, si);
            }
        }
    }
    loop {
        while let Some((o, s)) = work.pop() {
            for t in &l.targets[o][s] {
                if let Target::Sec(o2, s2, _) = t {
                    if l.objs[*o2].secs[*s2].keep {
                        mark(&mut live, &mut work, *o2, *s2);
                    }
                }
            }
        }
        for oi in 0..l.objs.len() {
            for si in 0..l.objs[oi].secs.len() {
                let sec = &l.objs[oi].secs[si];
                let follows = if sec.sel == 5 && sec.assoc > 0 {
                    Some((oi, sec.assoc - 1))
                } else {
                    pdata_fn[oi][si]
                };
                if let Some((fo, fs)) = follows.filter(|_| sec.keep && !live[oi][si]) {
                    if live[fo][fs] {
                        mark(&mut live, &mut work, oi, si);
                    }
                }
            }
        }
        if work.is_empty() {
            break;
        }
    }
    l.imp_used.iter_mut().for_each(|b| *b = false);
    l.thunk_used.iter_mut().for_each(|b| *b = false);
    for (oi, o) in l.objs.iter_mut().enumerate() {
        for (si, s) in o.secs.iter_mut().enumerate() {
            if s.keep && !live[oi][si] {
                s.keep = false;
            } else if s.keep {
                for t in &l.targets[oi][si] {
                    if let Target::Imp(k, is_imp) = t {
                        l.imp_used[*k] = true;
                        l.thunk_used[*k] |= !is_imp;
                    }
                }
            }
        }
    }
}

fn finish(mut l: L, entry: &str, dll: Option<(&str, Vec<&str>)>) -> Result<Vec<u8>, String> {
    let image_base = if dll.is_some() {
        DLL_IMAGE_BASE
    } else {
        EXE_IMAGE_BASE
    };
    let machine = l.objs.first().map_or(X64, |o| o.machine);
    let (thunk_size, pdata_size) = if machine == ARM64 { (16, 8) } else { (8, 12) };
    // Associative COMDATs follow their parent.
    for o in &mut l.objs {
        for _ in 0..4 {
            for si in 0..o.secs.len() {
                let a = o.secs[si].assoc;
                if o.secs[si].sel == 5 && a > 0 {
                    let pk = o.secs.get(a - 1).is_some_and(|p| p.keep);
                    o.secs[si].keep &= pk;
                }
            }
        }
    }
    // Resolve every relocation target (also marks the imports that are really used).
    for oi in 0..l.objs.len() {
        let mut per = vec![];
        for si in 0..l.objs[oi].secs.len() {
            let mut ts = vec![];
            if l.objs[oi].secs[si].keep {
                for ri in 0..l.objs[oi].secs[si].relocs.len() {
                    let (_, sym, _) = l.objs[oi].secs[si].relocs[ri];
                    match l.resolve(oi, sym as usize, 0) {
                        Ok(t) => ts.push(t),
                        Err(e) => {
                            l.unresolved.insert(e);
                            ts.push(Target::Abs(0));
                        }
                    }
                }
            }
            per.push(ts);
        }
        l.targets.push(per);
    }
    let entry_t = match l.lookup(entry, 0)? {
        Some(t) => t,
        None => {
            l.unresolved.insert(format!("{entry} (entry point)"));
            Target::Abs(0)
        }
    };
    let tls_t = l.lookup("_tls_used", 0)?;
    let mut exported = vec![];
    for name in dll.iter().flat_map(|(_, exports)| exports) {
        match l.lookup(name, 0)? {
            Some(t) => exported.push(t),
            None => {
                l.unresolved.insert(format!("{name} (export)"));
            }
        }
    }
    if !l.unresolved.is_empty() {
        let v: Vec<_> = l.unresolved.iter().take(30).cloned().collect();
        return Err(format!(
            "PE link: {} unresolved symbol(s): {}",
            l.unresolved.len(),
            v.join(", ")
        ));
    }

    let roots: Vec<Target> = std::iter::once(&entry_t)
        .chain(&tls_t)
        .chain(&exported)
        .cloned()
        .collect();
    gc_sections(&mut l, &roots);
    let export_table = dll
        .as_ref()
        .map(|(name, exports)| ExportTable::layout(name, exports));
    let mut sites = 0usize;
    for (oi, o) in l.objs.iter().enumerate() {
        for (si, s) in o.secs.iter().enumerate() {
            if s.keep {
                for (r, t) in s.relocs.iter().zip(&l.targets[oi][si]) {
                    sites += (r.2 == 1 && !matches!(t, Target::Abs(_))) as usize;
                }
            }
        }
    }

    // Group the kept sections; order inside a group is by `$suffix`, then input order.
    let mut items: BTreeMap<Grp, Vec<(String, usize, usize)>> = BTreeMap::new();
    for (oi, o) in l.objs.iter().enumerate() {
        for (si, s) in o.secs.iter().enumerate() {
            if let (true, Some(g)) = (s.keep, s.grp) {
                // `.tls` (no `$`) sorts before `.tls$x`; tlssup's `_tls_start` must open the TLS image
                let key = s
                    .name
                    .split_once('$')
                    .map(|x| format!("${}", x.1))
                    .unwrap_or_default();
                items.entry(g).or_default().push((key, oi, si));
            }
        }
    }
    for v in items.values_mut() {
        v.sort();
    }
    let sec_align = |s: &Sec| match (s.chars >> 20) & 15 {
        0 => 16,
        n => 1u64 << (n - 1),
    };
    let mut goff: Vec<Vec<u64>> = l.objs.iter().map(|o| vec![0; o.secs.len()]).collect();
    let mut sizes: BTreeMap<Grp, u64> = BTreeMap::new();
    let nthunks = l.thunk_used.iter().filter(|&&b| b).count();
    let mut common_off: BTreeMap<String, u64> = BTreeMap::new();
    let list_used = l
        .targets
        .iter()
        .flatten()
        .flatten()
        .any(|t| matches!(t, Target::List(_)));
    let mut list_base = 0;
    let mut export_base = 0;
    let mut data_init = 0;
    for g in [
        Grp::Text,
        Grp::Rdata,
        Grp::Data,
        Grp::Bss,
        Grp::Pdata,
        Grp::Xdata,
        Grp::Crt,
        Grp::Tls,
    ] {
        let mut off = if g == Grp::Bss {
            data_init = sizes.get(&Grp::Data).copied().unwrap_or(0);
            data_init
        } else {
            0
        };
        for &(_, oi, si) in items.get(&g).map(|v| &v[..]).unwrap_or(&[]) {
            let s = &l.objs[oi].secs[si];
            off = align(off, sec_align(s));
            goff[oi][si] = off;
            off += s.size as u64;
        }
        if g == Grp::Bss {
            for (n, &sz) in &l.commons {
                off = align(off, (sz as u64).next_power_of_two().min(16));
                common_off.insert(n.clone(), off);
                off += sz as u64;
            }
        }
        if g == Grp::Rdata && list_used {
            list_base = align(off, 16);
            off = list_base + 32;
        }
        if let (Grp::Rdata, Some(table)) = (g, &export_table) {
            export_base = align(off, 4);
            off = export_base + table.size as u64;
        }
        if g == Grp::Text {
            off = align(off, 8) + thunk_size * nthunks as u64; // thunks: FF 25 rel32 + padding
        }
        sizes.insert(g, off);
    }
    let thunk_base = sizes[&Grp::Text] - thunk_size * nthunks as u64;
    let data_total = sizes[&Grp::Bss].max(data_init);

    // Output sections.
    let mut outs: Vec<Out> = vec![];
    let mut grp_out: BTreeMap<Grp, usize> = BTreeMap::new();
    for (g, name, chars, vsize, raw_len) in [
        (
            Grp::Text,
            ".text",
            0x6000_0020u32,
            sizes[&Grp::Text],
            sizes[&Grp::Text],
        ),
        (
            Grp::Rdata,
            ".rdata",
            0x4000_0040,
            sizes[&Grp::Rdata],
            sizes[&Grp::Rdata],
        ),
        (Grp::Data, ".data", 0xC000_0040, data_total, data_init),
        (
            Grp::Pdata,
            ".pdata",
            0x4000_0040,
            sizes[&Grp::Pdata],
            sizes[&Grp::Pdata],
        ),
        (
            Grp::Xdata,
            ".xdata",
            0x4000_0040,
            sizes[&Grp::Xdata],
            sizes[&Grp::Xdata],
        ),
        (
            Grp::Crt,
            ".CRT",
            0x4000_0040,
            sizes[&Grp::Crt],
            sizes[&Grp::Crt],
        ),
        (
            Grp::Tls,
            ".tls",
            0xC000_0040,
            sizes[&Grp::Tls],
            sizes[&Grp::Tls],
        ),
    ] {
        if vsize == 0 {
            continue;
        }
        grp_out.insert(g, outs.len());
        if g == Grp::Data {
            grp_out.insert(Grp::Bss, outs.len());
        }
        outs.push(Out {
            name,
            chars,
            rva: 0,
            vsize: vsize as u32,
            raw: vec![0; raw_len as usize],
        });
    }

    // Import table (.idata): descriptors, ILTs, IATs (contiguous), hint/name entries, DLL names.
    let mut by_dll: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (k, i) in l.imps.iter().enumerate() {
        if l.imp_used[k] {
            by_dll.entry(&i.dll).or_default().push(k);
        }
    }
    for v in by_dll.values_mut() {
        v.sort_by_key(|&k| (l.imps[k].name.clone(), l.imps[k].ord));
    }
    let has_idata = !by_dll.is_empty();
    let desc_sz = align(20 * (by_dll.len() as u64 + 1), 8);
    let tab_sz: u64 = by_dll.values().map(|v| 8 * (v.len() as u64 + 1)).sum();
    let mut iat_rel = vec![0u32; l.imps.len()]; // offset inside .idata
    let mut hn_rel = vec![0u32; l.imps.len()];
    let mut dll_rel: BTreeMap<&str, u32> = BTreeMap::new();
    let mut cur = desc_sz + 2 * tab_sz;
    let mut ilt_rel: BTreeMap<&str, u32> = BTreeMap::new();
    let mut iat_start: BTreeMap<&str, u32> = BTreeMap::new();
    let (mut ilt_at, mut iat_at) = (desc_sz, desc_sz + tab_sz);
    for (&dll, v) in &by_dll {
        ilt_rel.insert(dll, ilt_at as u32);
        iat_start.insert(dll, iat_at as u32);
        for (j, &k) in v.iter().enumerate() {
            iat_rel[k] = (iat_at + 8 * j as u64) as u32;
        }
        ilt_at += 8 * (v.len() as u64 + 1);
        iat_at += 8 * (v.len() as u64 + 1);
    }
    for (&dll, v) in &by_dll {
        for &k in v {
            if l.imps[k].ord.is_none() {
                hn_rel[k] = cur as u32;
                cur += align(2 + l.imps[k].name.len() as u64 + 1, 2);
            }
        }
        dll_rel.insert(dll, cur as u32);
        cur += dll.len() as u64 + 1;
    }
    let idata_size = cur;

    // RVAs.
    let nsec = outs.len() + has_idata as usize + (sites > 0) as usize;
    let hdr = align(0x40 + 4 + 20 + 240 + 40 * nsec as u64, FILE_ALIGN as u64) as u32;
    let mut rva = align(hdr as u64, SEC_ALIGN as u64) as u32;
    for o in &mut outs {
        o.rva = rva;
        rva += align(o.vsize as u64, SEC_ALIGN as u64) as u32;
    }
    let idata_rva = rva;
    if has_idata {
        rva += align(idata_size, SEC_ALIGN as u64) as u32;
    }
    let reloc_rva = rva;

    let orva: Vec<u32> = outs.iter().map(|o| o.rva).collect();
    let out_of = |g: Grp| grp_out.get(&g).copied();
    // (RVA, containing output section index; idata = usize::MAX)
    let addr = |t: &Target| -> Result<(u64, Option<usize>), String> {
        Ok(match t {
            Target::Sec(o, s, off) => {
                let g = l.objs[*o].secs[*s]
                    .grp
                    .ok_or("reference to dropped section")?;
                let oi = out_of(g).ok_or("section without output")?;
                (orva[oi] as u64 + goff[*o][*s] + *off as u64, Some(oi))
            }
            Target::Abs(v) => (*v, None),
            Target::Imp(k, true) => (idata_rva as u64 + iat_rel[*k] as u64, Some(usize::MAX)),
            Target::Imp(k, false) => {
                let n = l.thunk_used[..*k].iter().filter(|&&b| b).count() as u64;
                let t = out_of(Grp::Text).ok_or("no .text")?;
                (orva[t] as u64 + thunk_base + thunk_size * n, Some(t))
            }
            Target::Common(n) => {
                let d = out_of(Grp::Data).ok_or("no .data")?;
                (orva[d] as u64 + common_off[n], Some(d))
            }
            Target::ImageBase => (0, None),
            Target::List(o) => {
                let r = out_of(Grp::Rdata).ok_or("no .rdata")?;
                (orva[r] as u64 + list_base + *o as u64, Some(r))
            }
        })
    };

    // Copy section contents and apply relocations.
    let mut base_sites: Vec<u32> = vec![];
    for (oi, o) in l.objs.iter().enumerate() {
        for (si, s) in o.secs.iter().enumerate() {
            let Some(g) = s.grp.filter(|_| s.keep) else {
                continue;
            };
            let out_i = out_of(g).unwrap();
            let base = goff[oi][si] as usize;
            let obuf_rva = orva[out_i] as u64;
            if g != Grp::Bss {
                outs[out_i].raw[base..base + s.data.len()].copy_from_slice(&s.data);
            }
            for (ri, &(roff, _, ty)) in s.relocs.iter().enumerate() {
                let t = &l.targets[oi][si][ri];
                let at = base + roff as usize;
                let p = obuf_rva + at as u64;
                let (sv, sec_i) = addr(t)?;
                let width = match ty {
                    0 => continue,
                    1 => 8,
                    10 => 2,
                    _ => 4,
                };
                let buf = &mut outs[out_i].raw;
                let cur = buf
                    .get(at..at + width)
                    .ok_or_else(|| format!("{}: relocation outside section {}", o.name, s.name))?;
                let ex: i64 = match width {
                    8 => i64::from_le_bytes(cur.try_into().unwrap()),
                    2 => u16::from_le_bytes(cur.try_into().unwrap()) as i64,
                    _ => i32::from_le_bytes(cur.try_into().unwrap()) as i64,
                };
                let abs = matches!(t, Target::Abs(_));
                let chk = |v: i64| -> Result<[u8; 4], String> {
                    i32::try_from(v)
                        .map(|x| x.to_le_bytes())
                        .map_err(|_| format!("{}: relocation overflow in {}", o.name, s.name))
                };
                let sec_start = |i: Option<usize>| match i {
                    Some(usize::MAX) => idata_rva as i64,
                    Some(i) => orva[i] as i64,
                    None => 0,
                };
                let sv = sv as i64;
                if ty >= ARM64_INSTRUCTION {
                    let in_section = sv - sec_start(sec_i);
                    let new = aarch64::patched_coff(
                        ty - ARM64_INSTRUCTION,
                        ex as u32,
                        sv,
                        p as i64,
                        in_section,
                    )
                    .ok_or_else(|| {
                        format!(
                            "{}: unsupported or out of range arm64 relocation {} in {}",
                            o.name,
                            ty - ARM64_INSTRUCTION,
                            s.name
                        )
                    })?;
                    buf[at..at + 4].copy_from_slice(&new.to_le_bytes());
                    continue;
                }
                match ty {
                    1 => {
                        let v = if abs { sv } else { image_base as i64 + sv } + ex;
                        buf[at..at + 8].copy_from_slice(&v.to_le_bytes());
                        if !abs {
                            base_sites.push(p as u32);
                        }
                    }
                    3 => buf[at..at + 4].copy_from_slice(&chk(sv + ex)?),
                    4..=9 => {
                        let v = sv + ex - (p as i64 + 4 + (ty as i64 - 4));
                        buf[at..at + 4].copy_from_slice(&chk(v)?)
                    }
                    10 => {
                        let n = sec_i.map(|i| if i == usize::MAX { orva.len() } else { i }).unwrap_or(0) + 1;
                        buf[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
                    }
                    11 => {
                        let v = sv + ex - sec_start(sec_i);
                        buf[at..at + 4].copy_from_slice(&chk(v)?)
                    }
                    2 => {
                        return Err(format!(
                            "{}: 32-bit absolute relocation (ADDR32) cannot be used with a 64-bit image base",
                            o.name
                        ))
                    }
                    _ => {
                        return Err(format!(
                            "{}: unsupported relocation type {ty} in {}",
                            o.name, s.name
                        ))
                    }
                }
            }
        }
    }
    // Thunks: jmp [rip+IAT slot]
    if nthunks > 0 {
        let t = out_of(Grp::Text).unwrap();
        for (n, (k, _)) in l
            .thunk_used
            .iter()
            .enumerate()
            .filter(|(_, &u)| u)
            .enumerate()
        {
            let at = (thunk_base + thunk_size * n as u64) as usize;
            let p = outs[t].rva as u64 + at as u64;
            let slot = idata_rva as u64 + iat_rel[k] as u64;
            let b = &mut outs[t].raw[at..at + thunk_size as usize];
            if machine == ARM64 {
                let code = aarch64::jump_through(slot as i64, p as i64)
                    .ok_or("import table too far from .text")?;
                b.copy_from_slice(&code.map(u32::to_le_bytes).concat());
                continue;
            }
            let rel = (slot as i64 - (p as i64 + 6)) as i32;
            b[..2].copy_from_slice(&[0xFF, 0x25]);
            b[2..6].copy_from_slice(&rel.to_le_bytes());
            b[6..].copy_from_slice(&[0xCC, 0xCC]);
        }
    }
    // .pdata must be sorted by BeginAddress for the unwinder's binary search.
    if let Some(i) = out_of(Grp::Pdata) {
        let raw = &mut outs[i].raw;
        if !raw.len().is_multiple_of(pdata_size) {
            return Err(format!(".pdata size is not a multiple of {pdata_size}"));
        }
        let mut e: Vec<&[u8]> = raw.chunks(pdata_size).collect();
        e.sort_by_key(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
        *raw = e.concat();
    }
    let mut export_directory = (0, 0);
    if let (Some((name, exports)), Some(table)) = (&dll, &export_table) {
        let holder = out_of(Grp::Rdata).ok_or("no .rdata")?;
        let at = outs[holder].rva + export_base as u32;
        let addresses = exported
            .iter()
            .map(|t| Ok(addr(t)?.0 as u32))
            .collect::<Result<Vec<u32>, String>>()?;
        let bytes = table.bytes(at, name, exports, &addresses);
        outs[holder].raw[export_base as usize..][..bytes.len()].copy_from_slice(&bytes);
        export_directory = (at, table.size);
    }
    // .idata contents.
    let mut idata = vec![];
    if has_idata {
        idata = vec![0u8; idata_size as usize];
        let w64 =
            |b: &mut Vec<u8>, at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
        let w32 =
            |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        for (di, (&dll, v)) in by_dll.iter().enumerate() {
            let d = 20 * di;
            w32(&mut idata, d, idata_rva + ilt_rel[dll]);
            w32(&mut idata, d + 12, idata_rva + dll_rel[dll]);
            w32(&mut idata, d + 16, idata_rva + iat_start[dll]);
            for &k in v {
                let e = match l.imps[k].ord {
                    Some(o) => (1u64 << 63) | o as u64,
                    None => (idata_rva + hn_rel[k]) as u64,
                };
                w64(&mut idata, iat_rel[k] as usize, e);
                let ilt = ilt_rel[dll] as usize + (iat_rel[k] - iat_start[dll]) as usize;
                w64(&mut idata, ilt, e);
                if l.imps[k].ord.is_none() {
                    let h = hn_rel[k] as usize;
                    idata[h..h + 2].copy_from_slice(&l.imps[k].hint.to_le_bytes());
                    let n = l.imps[k].name.as_bytes();
                    idata[h + 2..h + 2 + n.len()].copy_from_slice(n);
                }
            }
            let n = dll.as_bytes();
            let at = dll_rel[dll] as usize;
            idata[at..at + n.len()].copy_from_slice(n);
        }
    }
    // Base relocations (DIR64 only).
    base_sites.sort_unstable();
    base_sites.dedup();
    let mut reloc = vec![];
    let mut i = 0;
    while i < base_sites.len() {
        let page = base_sites[i] & !0xFFF;
        let mut ents = vec![];
        while i < base_sites.len() && base_sites[i] & !0xFFF == page {
            ents.push((10u16 << 12) | (base_sites[i] & 0xFFF) as u16);
            i += 1;
        }
        if ents.len() % 2 == 1 {
            ents.push(0);
        }
        put32(&mut reloc, page);
        put32(&mut reloc, 8 + 2 * ents.len() as u32);
        for e in ents {
            put16(&mut reloc, e);
        }
    }

    // Headers.
    let entry_rva = addr(&entry_t)?.0 as u32;
    let tls = match &tls_t {
        Some(t) => Some(addr(t)?.0 as u32),
        None => None,
    };
    if out_of(Grp::Tls).is_some() {
        let directory =
            tls.ok_or("PE link: a .tls section needs `_tls_used` (link the mingw tlssup.o)")?;
        let of_threads = |s: &&Sec| s.keep && s.grp == Some(Grp::Tls);
        let sections = l.objs.iter().flat_map(|o| &o.secs).filter(of_threads);
        let strictest = sections.map(sec_align).max().unwrap_or(1);
        let characteristics = (strictest.ilog2() + 1) << 20;
        let at = directory + 36;
        let holder = outs
            .iter_mut()
            .find(|o| (o.rva..o.rva + o.raw.len() as u32).contains(&at))
            .ok_or("PE link: `_tls_used` has no data")?;
        let field = (at - holder.rva) as usize;
        holder
            .raw
            .get_mut(field..field + 4)
            .ok_or("PE link: `_tls_used` is cut short")?
            .copy_from_slice(&characteristics.to_le_bytes());
    }
    let sz = |g: Grp| {
        out_of(g)
            .map(|i| align(outs[i].vsize as u64, SEC_ALIGN as u64))
            .unwrap_or(0)
    };
    let size_of_image = align(
        reloc_rva as u64
            + if sites > 0 {
                align(reloc.len() as u64, SEC_ALIGN as u64)
            } else {
                0
            },
        SEC_ALIGN as u64,
    ) as u32;
    let mut h = vec![];
    h.extend_from_slice(b"MZ");
    h.resize(0x3C, 0);
    put32(&mut h, 0x40);
    h.extend_from_slice(b"PE\0\0");
    put16(&mut h, machine);
    put16(&mut h, nsec as u16);
    put32(&mut h, 0); // TimeDateStamp: patched with the image hash below
    put32(&mut h, 0);
    put32(&mut h, 0);
    put16(&mut h, 240);
    put16(&mut h, 0x0022 | if dll.is_some() { IS_DLL } else { 0 });
    put16(&mut h, 0x20B);
    h.extend_from_slice(&[14, 0]);
    put32(&mut h, sz(Grp::Text) as u32);
    let init_sz: u64 = [
        Grp::Rdata,
        Grp::Data,
        Grp::Pdata,
        Grp::Xdata,
        Grp::Crt,
        Grp::Tls,
    ]
    .iter()
    .map(|&g| sz(g))
    .sum::<u64>()
        + align(idata_size, SEC_ALIGN as u64)
        + if sites > 0 {
            align(reloc.len() as u64, SEC_ALIGN as u64)
        } else {
            0
        };
    put32(&mut h, init_sz as u32);
    put32(&mut h, 0);
    put32(&mut h, entry_rva);
    put32(&mut h, outs.first().map(|o| o.rva).unwrap_or(0));
    put64(&mut h, image_base);
    put32(&mut h, SEC_ALIGN);
    put32(&mut h, FILE_ALIGN);
    for v in [6u16, 0, 0, 0, 6, 0] {
        put16(&mut h, v); // OS, image, subsystem versions
    }
    put32(&mut h, 0);
    put32(&mut h, size_of_image);
    put32(&mut h, hdr);
    put32(&mut h, 0); // checksum
    put16(&mut h, 3); // console
    put16(&mut h, 0x8160); // HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT | TERMINAL_SERVER_AWARE
    put64(&mut h, STACK_RESERVE);
    put64(&mut h, 0x1000);
    put64(&mut h, 0x10_0000);
    put64(&mut h, 0x1000);
    put32(&mut h, 0);
    put32(&mut h, 16);
    let mut dirs = [(0u32, 0u32); 16];
    dirs[0] = export_directory;
    if has_idata {
        dirs[1] = (idata_rva, desc_sz as u32);
        let first = iat_start.values().min().copied().unwrap_or(0);
        dirs[12] = (idata_rva + first, tab_sz as u32);
    }
    if let Some(i) = out_of(Grp::Pdata) {
        dirs[3] = (outs[i].rva, outs[i].vsize);
    }
    if sites > 0 {
        dirs[5] = (reloc_rva, reloc.len() as u32);
    }
    if let Some(t) = tls {
        dirs[9] = (t, 40);
    }
    for (a, b) in dirs {
        put32(&mut h, a);
        put32(&mut h, b);
    }
    // Section table + file layout.
    let mut body = vec![];
    let mut all: Vec<(&str, u32, u32, u32, &[u8])> = outs
        .iter()
        .map(|o| (o.name, o.chars, o.rva, o.vsize, &o.raw[..]))
        .collect();
    if has_idata {
        all.push((
            ".idata",
            0xC000_0040,
            idata_rva,
            idata_size as u32,
            &idata[..],
        ));
    }
    if sites > 0 {
        all.push((
            ".reloc",
            0x4200_0040,
            reloc_rva,
            reloc.len() as u32,
            &reloc[..],
        ));
    }
    let mut fpos = hdr as u64;
    for (name, chars, srva, vsize, raw) in all {
        let rawsz = align(raw.len() as u64, FILE_ALIGN as u64);
        let mut nm = name.as_bytes().to_vec();
        nm.resize(8, 0);
        h.extend_from_slice(&nm);
        put32(&mut h, vsize);
        put32(&mut h, srva);
        put32(&mut h, rawsz as u32);
        put32(&mut h, if rawsz == 0 { 0 } else { fpos as u32 });
        put32(&mut h, 0);
        put32(&mut h, 0);
        put32(&mut h, 0);
        put32(&mut h, chars);
        body.extend_from_slice(raw);
        body.resize(body.len() + (rawsz as usize - raw.len()), 0);
        fpos += rawsz;
    }
    h.resize(hdr as usize, 0);
    h.extend_from_slice(&body);
    // Deterministic TimeDateStamp: FNV-1a of the image (stamp field zero), like /Brepro.
    let mut x: u32 = 0x811C_9DC5;
    for &b in &h {
        x = (x ^ b as u32).wrapping_mul(0x0100_0193);
    }
    h[0x40 + 8..0x40 + 12].copy_from_slice(&x.to_le_bytes());
    Ok(h)
}
