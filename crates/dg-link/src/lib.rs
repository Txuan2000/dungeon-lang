//! Tiny static linker: x86-64 or AArch64 ELF relocatable objects + `ar` archives -> static `ET_EXEC` or
//! static-PIE (`ET_DYN` + `RELATIVE` relocations + `PT_DYNAMIC`), both with `PT_GNU_RELRO`, a
//! non-exec stack, `.eh_frame`/`.eh_frame_hdr`, a section header table and `.symtab`.
//! Pure: bytes in, bytes out. See DESIGN.md "bước B" and TIEN-DO.md for the limitation list.
#![forbid(unsafe_code)]

use object::elf::*;
use object::read::archive::{ArchiveFile, ArchiveOffset};
use object::read::elf::{ElfFile64, SectionHeader};
use object::{
    Endianness, Object, ObjectComdat, ObjectSection, ObjectSymbol, RelocationFlags,
    RelocationTarget, SectionIndex, SymbolIndex, SymbolSection,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod aarch64;
mod pe;
pub use pe::{link_dll, link_pe, Dll, ImportLib};

pub struct Input {
    pub name: String,
    pub data: Vec<u8>,
}

type Obj<'a> = ElfFile64<'a>;
const LE: Endianness = Endianness::Little;
const DEFAULT_THREAD_STACK: u64 = 16 << 20;
const CACHE_LINE: u64 = 64;
const NONE: u64 = u64::MAX;
/// Names the linker itself defines (only when no object does).
const LD_NAMES: [&str; 17] = [
    "__preinit_array_start",
    "__preinit_array_end",
    "__init_array_start",
    "__init_array_end",
    "__fini_array_start",
    "__fini_array_end",
    "__executable_start",
    "__ehdr_start",
    "etext",
    "_etext",
    "__etext",
    "edata",
    "_edata",
    "__bss_start",
    "end",
    "_end",
    "__end",
];

/// Output classes in layout order. Tbss takes no address space (TLS image only).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Class {
    Ro,
    Text,
    Tdata,
    Relro,
    PreInit,
    Init,
    Fini,
    Data,
    Bss,
    Tbss,
}

impl Class {
    fn name(self) -> &'static str {
        match self {
            Class::Ro => ".rodata",
            Class::Text => ".text",
            Class::Tdata => ".tdata",
            Class::Relro => ".data.rel.ro",
            Class::PreInit => ".preinit_array",
            Class::Init => ".init_array",
            Class::Fini => ".fini_array",
            Class::Data => ".data",
            Class::Bss => ".bss",
            Class::Tbss => ".tbss",
        }
    }
}

fn classify(name: &str, ty: SectionType, fl: u64) -> Option<Class> {
    if fl & SHF_ALLOC.0 == 0 || matches!(ty, SHT_NULL | SHT_NOTE | SHT_X86_64_UNWIND) {
        return None;
    }
    let nobits = ty == SHT_NOBITS;
    Some(if fl & SHF_TLS.0 != 0 {
        if nobits {
            Class::Tbss
        } else {
            Class::Tdata
        }
    } else if fl & SHF_EXECINSTR.0 != 0 {
        Class::Text
    } else if ty == SHT_PREINIT_ARRAY {
        Class::PreInit
    } else if ty == SHT_INIT_ARRAY || name.starts_with(".ctors") {
        Class::Init // ld puts .ctors into .init_array too
    } else if ty == SHT_FINI_ARRAY || name.starts_with(".dtors") {
        Class::Fini
    } else if fl & SHF_WRITE.0 == 0 {
        Class::Ro
    } else if nobits {
        Class::Bss
    } else if name.starts_with(".data.rel.ro") {
        Class::Relro
    } else {
        Class::Data
    })
}

/// ld's SORT_BY_INIT_PRIORITY key: prioritized sections first, ascending (for `.ctors.N` /
/// `.dtors.N` the priority is 65535 - N); the rest keep input order.
fn prio(name: &str) -> (u8, u32) {
    for (pre, inv) in [
        (".init_array.", false),
        (".fini_array.", false),
        (".ctors.", true),
        (".dtors.", true),
    ] {
        if let Some(n) = name.strip_prefix(pre).and_then(|n| n.parse::<u32>().ok()) {
            return (0, if inv { 65535u32.saturating_sub(n) } else { n });
        }
    }
    (1, 0)
}

struct G {
    obj: usize,
    idx: SymbolIndex,
    weak: bool,
    common: Option<(u64, u64)>, // (size, align)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Machine {
    X86_64,
    Aarch64,
}

impl Machine {
    fn of(f: &Obj) -> Option<Machine> {
        match f.elf_header().e_machine.get(LE) {
            EM_X86_64 => Some(Machine::X86_64),
            EM_AARCH64 => Some(Machine::Aarch64),
            _ => None,
        }
    }

    fn number(self) -> u64 {
        match self {
            Machine::X86_64 => EM_X86_64.0 as u64,
            Machine::Aarch64 => EM_AARCH64.0 as u64,
        }
    }

    fn largest_page(self) -> u64 {
        match self {
            Machine::X86_64 => 0x1000,
            Machine::Aarch64 => 0x10000,
        }
    }

    fn relative_relocation(self) -> u64 {
        match self {
            Machine::X86_64 => R_X86_64_RELATIVE.0 as u64,
            Machine::Aarch64 => R_AARCH64_RELATIVE.0 as u64,
        }
    }

    fn thread_pointer(self, tls_start: u64, tls_size: u64, tls_align: u64) -> u64 {
        match self {
            Machine::X86_64 => tls_start + align(tls_size, tls_align),
            Machine::Aarch64 => tls_start - align(2 * 8, tls_align),
        }
    }
}

fn parse<'a>(data: &'a [u8], what: &str) -> Result<Obj<'a>, String> {
    let f = Obj::parse(data).map_err(|e| format!("{what}: {e}"))?;
    if Machine::of(&f).is_none() || f.elf_header().e_type.get(LE) != ET_REL {
        return Err(format!(
            "{what}: not an x86-64 or AArch64 relocatable object"
        ));
    }
    Ok(f)
}

struct Segments {
    page: u64,
    starts_after_a_jump: Vec<u64>,
}

impl Segments {
    fn next(&mut self, cur: u64) -> u64 {
        if cur.is_multiple_of(self.page) {
            return cur;
        }
        self.starts_after_a_jump.push(cur + self.page);
        cur + self.page
    }

    fn file_offset(&self, at: u64) -> u64 {
        let jumps = self.starts_after_a_jump.iter().filter(|s| **s <= at);
        at - jumps.count() as u64 * self.page
    }

    fn file_bytes(&self, image: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(image.len());
        let mut from = 0;
        for start in &self.starts_after_a_jump {
            out.extend_from_slice(&image[from..(start - self.page) as usize]);
            from = *start as usize;
        }
        out.extend_from_slice(&image[from..]);
        out
    }
}

fn align(v: u64, a: u64) -> u64 {
    let a = a.max(1);
    v.div_ceil(a) * a
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

struct Linker<'a> {
    machine: Option<Machine>,
    objs: Vec<Obj<'a>>,
    names: Vec<String>,
    globals: BTreeMap<String, G>,
    undef: BTreeSet<String>,
}

impl<'a> Linker<'a> {
    fn add(&mut self, f: Obj<'a>, name: String) -> Result<(), String> {
        let machine = Machine::of(&f);
        if self
            .machine
            .get_or_insert(machine.unwrap_or(Machine::X86_64))
            != &machine.unwrap_or(Machine::X86_64)
        {
            return Err(format!("{name}: objects for different processors"));
        }
        let o = self.objs.len();
        for s in f.symbols() {
            let n = s.name().map_err(|e| format!("{name}: {e}"))?;
            if s.is_local() || n.is_empty() {
                continue;
            }
            if s.elf_symbol().st_type() == STT_GNU_IFUNC {
                return Err(format!(
                    "{name}: STT_GNU_IFUNC symbol `{n}` is not supported"
                ));
            }
            let weak = s.is_weak();
            let mk = |common| G {
                obj: o,
                idx: s.index(),
                weak,
                common,
            };
            match s.section() {
                SymbolSection::Undefined => {
                    if !weak {
                        self.undef.insert(n.to_string());
                    }
                }
                SymbolSection::Common => match self.globals.get_mut(n) {
                    None => {
                        self.globals
                            .insert(n.to_string(), mk(Some((s.size(), s.address().max(1)))));
                    }
                    Some(G {
                        common: Some(c), ..
                    }) => *c = (c.0.max(s.size()), c.1.max(s.address())),
                    Some(_) => {}
                },
                _ => match self.globals.get(n) {
                    // an earlier strong def beats a weak one; first weak beats later weak
                    Some(g) if g.common.is_none() && (!g.weak || weak) => {
                        if !g.weak && !weak {
                            return Err(format!(
                                "duplicate symbol `{n}` in {} and {name}",
                                self.names[g.obj]
                            ));
                        }
                    }
                    _ => {
                        self.globals.insert(n.to_string(), mk(None));
                    }
                },
            }
        }
        self.objs.push(f);
        self.names.push(name);
        Ok(())
    }
}

/// An `ar` archive. Members are found through the archive's own symbol index (members are only
/// parsed once extracted); an archive without an index is read member by member instead.
struct Arch<'a> {
    name: String,
    data: &'a [u8],
    file: ArchiveFile<'a>,
    eager: Option<Vec<(String, &'a [u8])>>,
    idx: HashMap<String, u64>, // symbol -> member id (header offset, or position when eager)
    taken: HashSet<u64>,
}

impl<'a> Arch<'a> {
    fn new(inp: &'a Input) -> Result<Self, String> {
        let e = |e: object::read::Error| format!("{}: {e}", inp.name);
        let file = ArchiveFile::parse(&inp.data[..]).map_err(e)?;
        let mut idx = HashMap::new();
        for s in file
            .symbols()
            .ok()
            .flatten()
            .into_iter()
            .flatten()
            .flatten()
        {
            idx.entry(lossy(s.name())).or_insert(s.offset().0);
        }
        let mut eager = None;
        if idx.is_empty() {
            let mut v: Vec<(String, &[u8])> = vec![];
            for m in file.members() {
                let m = m.map_err(e)?;
                let name = format!("{}({})", inp.name, lossy(m.name()));
                let bytes = m.data(&inp.data[..]).map_err(|x| format!("{name}: {x}"))?;
                for s in parse(bytes, &name)?.symbols() {
                    if !s.is_local() && !s.is_undefined() {
                        if let Ok(n) = s.name() {
                            idx.entry(n.to_string()).or_insert(v.len() as u64);
                        }
                    }
                }
                v.push((name, bytes));
            }
            eager = Some(v);
        }
        Ok(Arch {
            name: inp.name.clone(),
            data: &inp.data[..],
            file,
            eager,
            idx,
            taken: HashSet::new(),
        })
    }

    fn get(&self, m: u64) -> Result<(String, &'a [u8]), String> {
        if let Some(v) = &self.eager {
            let (n, b) = &v[m as usize];
            return Ok((n.clone(), b));
        }
        let mm = self
            .file
            .member(ArchiveOffset(m))
            .map_err(|e| format!("{}: {e}", self.name))?;
        let name = format!("{}({})", self.name, lossy(mm.name()));
        let b = mm.data(self.data).map_err(|e| format!("{name}: {e}"))?;
        Ok((name, b))
    }
}

type SecList = Vec<(usize, usize)>;
/// Merged strings or constants: (bytes, offset of each distinct piece, align).
type StrGroup = (Vec<u8>, BTreeMap<Vec<u8>, u64>, u64);

/// Input section whose bytes are re-packed into an output chunk: (input offset, length, output
/// offset relative to the chunk; None = dropped).
struct Remap {
    anchor: usize, // 0 = .eh_frame, 1.. = merged string groups
    pieces: Vec<(u64, u64, Option<u64>)>,
}

#[derive(Default)]
struct Sh {
    name: String,
    ty: u32,
    fl: u64,
    addr: u64,
    off: u64,
    size: u64,
    link: u32,
    info: u32,
    al: u64,
    es: u64,
}

struct SymOut {
    name: String,
    info: u8,
    shndx: u16,
    value: u64,
    size: u64,
}

fn leb(d: &[u8], p: &mut usize) -> Option<()> {
    while *d.get(*p)? & 0x80 != 0 {
        *p += 1;
    }
    *p += 1;
    Some(())
}

fn enc_size(e: u8) -> Option<usize> {
    match e & 0x0f {
        0x00 | 0x04 | 0x0c => Some(8),
        0x03 | 0x0b => Some(4),
        _ => None,
    }
}

/// Pointer encoding of FDE `pc_begin` in a CIE record (whole record, length word included).
fn cie_enc(r: &[u8]) -> Option<u8> {
    let ver = *r.get(8)?;
    let mut p = 9;
    while *r.get(p)? != 0 {
        p += 1;
    }
    let aug = &r[9..p];
    p += 1;
    if !aug.starts_with(b"z") {
        return Some(0);
    }
    leb(r, &mut p)?;
    leb(r, &mut p)?;
    if ver == 1 {
        p += 1;
    } else {
        leb(r, &mut p)?;
    }
    leb(r, &mut p)?;
    let mut enc = 0;
    for &c in &aug[1..] {
        match c {
            b'R' => {
                enc = *r.get(p)?;
                p += 1;
            }
            b'L' => p += 1,
            b'P' => {
                let e = *r.get(p)?;
                p += 1 + enc_size(e)?;
            }
            b'S' | b'B' => {}
            _ => break,
        }
    }
    Some(enc)
}

/// Can `GOTPCRELX` at `off` become a direct access? (`mov x@GOT(%rip),r` -> `lea`, `call *`, `jmp *`)
fn can_relax(d: &[u8], off: u64) -> bool {
    let o = off as usize;
    if o < 2 || o + 4 > d.len() {
        return false;
    }
    match (d[o - 2], d[o - 1]) {
        (0x8b, m) => m & 0xc7 == 0x05,
        (0xff, m) => m == 0x15 || m == 0x25,
        _ => false,
    }
}

/// Links `inputs` (objects and archives, in command-line order) into a static ELF64
/// `ET_EXEC` whose entry point is the symbol `entry`. Same inputs give the same bytes.
pub fn link_static(inputs: &[Input], entry: &str) -> Result<Vec<u8>, String> {
    link(inputs, entry, false, Keep::Everything)
}

/// Same, but a static-PIE (`ET_DYN`, self-relocating, ASLR-able). The
/// inputs must be position independent (`-fPIE`, and a PIE musl with `rcrt1.o` as start file).
pub fn link_static_pie(inputs: &[Input], entry: &str) -> Result<Vec<u8>, String> {
    link(inputs, entry, true, Keep::Everything)
}

pub fn link_stripped_static_pie(inputs: &[Input], entry: &str) -> Result<Vec<u8>, String> {
    link(inputs, entry, true, Keep::OnlyWhatRuns)
}

fn holds_thread_offset(r_type: RelocationType) -> bool {
    matches!(
        r_type,
        R_X86_64_GOTTPOFF
            | R_AARCH64_TLSIE_ADR_GOTTPREL_PAGE21
            | R_AARCH64_TLSIE_LD64_GOTTPREL_LO12_NC
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Keep {
    Everything,
    OnlyWhatRuns,
}

fn target_section(
    objs: &[Obj],
    globals: &BTreeMap<String, G>,
    o: usize,
    target: RelocationTarget,
) -> Option<(usize, usize)> {
    let i = match target {
        RelocationTarget::Section(k) => return Some((o, k.0)),
        RelocationTarget::Symbol(i) => i,
        _ => return None,
    };
    let s = objs[o].symbol_by_index(i).ok()?;
    let (o, s) = if s.is_local() {
        (o, s)
    } else {
        let g = globals.get(s.name().ok()?)?;
        (g.obj, objs[g.obj].symbol_by_index(g.idx).ok()?)
    };
    match s.section() {
        SymbolSection::Section(k) => Some((o, k.0)),
        _ => None,
    }
}

fn unreachable_sections(
    objs: &[Obj],
    globals: &BTreeMap<String, G>,
    dropped: &[HashSet<usize>],
    entry: &str,
) -> Vec<HashSet<usize>> {
    let mut groups: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut work: Vec<(usize, usize)> = vec![];
    if let Some(g) = globals.get(entry) {
        if let Ok(SymbolSection::Section(k)) =
            objs[g.obj].symbol_by_index(g.idx).map(|s| s.section())
        {
            work.push((g.obj, k.0));
        }
    }
    let is_unwind_table = |name: &str| name == ".eh_frame";
    for (o, f) in objs.iter().enumerate() {
        for c in f.comdats() {
            let members: Vec<usize> = c.sections().map(|s| s.0).collect();
            for m in &members {
                groups.insert((o, *m), members.clone());
            }
        }
        for s in f.sections() {
            let h = s.elf_section_header();
            let (ty, fl) = (h.sh_type(LE), h.sh_flags(LE).0);
            let name = s.name().unwrap_or("");
            if fl & SHF_ALLOC.0 == 0 {
                continue;
            }
            let runs_without_a_reference = matches!(
                classify(name, ty, fl),
                Some(Class::PreInit | Class::Init | Class::Fini)
            ) || matches!(name, ".init" | ".fini")
                || fl & SHF_GNU_RETAIN.0 != 0;
            if runs_without_a_reference {
                work.push((o, s.index().0));
            }
            if !is_unwind_table(name) {
                continue;
            }
            for (_, r) in s.relocations() {
                let Some((to, ti)) = target_section(objs, globals, o, r.target()) else {
                    continue;
                };
                let is_code = objs[to]
                    .section_by_index(SectionIndex(ti))
                    .is_ok_and(|t| t.elf_section_header().sh_flags(LE).0 & SHF_EXECINSTR.0 != 0);
                let through_a_global = matches!(r.target(), RelocationTarget::Symbol(i)
                    if objs[o].symbol_by_index(i).is_ok_and(|x| !x.is_local()));
                if !is_code || through_a_global {
                    work.push((to, ti));
                }
            }
        }
    }
    let mut live: Vec<HashSet<usize>> = vec![HashSet::new(); objs.len()];
    while let Some((o, i)) = work.pop() {
        if dropped[o].contains(&i) || !live[o].insert(i) {
            continue;
        }
        if let Some(members) = groups.get(&(o, i)) {
            work.extend(members.iter().map(|m| (o, *m)));
        }
        let Ok(sec) = objs[o].section_by_index(SectionIndex(i)) else {
            continue;
        };
        if is_unwind_table(sec.name().unwrap_or("")) {
            continue;
        }
        for (_, r) in sec.relocations() {
            work.extend(target_section(objs, globals, o, r.target()));
        }
    }
    objs.iter()
        .zip(live)
        .map(|(f, live)| {
            f.sections()
                .filter(|s| {
                    s.elf_section_header().sh_flags(LE).0 & SHF_ALLOC.0 != 0
                        && !is_unwind_table(s.name().unwrap_or(""))
                        && !live.contains(&s.index().0)
                })
                .map(|s| s.index().0)
                .collect()
        })
        .collect()
}

fn bytes_after_the_field(r_type: RelocationType) -> i128 {
    match r_type {
        R_X86_64_PC32 | R_X86_64_PLT32 => 4,
        _ => 0,
    }
}

fn is_merged_data(h: &object::elf::SectionHeader64<Endianness>) -> bool {
    let fl = h.sh_flags(LE).0;
    fl & SHF_MERGE.0 != 0
        && fl & (SHF_WRITE.0 | SHF_TLS.0) == 0
        && fl & SHF_ALLOC.0 != 0
        && h.sh_type(LE) != SHT_NOBITS
}

type SectionId = (usize, usize);

fn references_into_merged_data(
    objs: &[Obj],
    globals: &BTreeMap<String, G>,
    dropped: &[HashSet<usize>],
) -> (HashMap<SectionId, BTreeSet<u64>>, HashSet<SectionId>) {
    let mut offsets: HashMap<SectionId, BTreeSet<u64>> = HashMap::new();
    let mut shifted_constants = HashSet::new();
    for (o, f) in objs.iter().enumerate() {
        for s in f.sections() {
            let is_loaded = s.elf_section_header().sh_flags(LE).0 & SHF_ALLOC.0 != 0;
            if !is_loaded || dropped[o].contains(&s.index().0) {
                continue;
            }
            for (_, r) in s.relocations() {
                let Some(to) = target_section(objs, globals, o, r.target()) else {
                    continue;
                };
                let Ok(section) = objs[to.0].section_by_index(SectionIndex(to.1)) else {
                    continue;
                };
                if !is_merged_data(section.elf_section_header()) {
                    continue;
                }
                let RelocationFlags::Elf { r_type } = r.flags() else {
                    continue;
                };
                let after = bytes_after_the_field(r_type);
                let named = match r.target() {
                    RelocationTarget::Symbol(i) => objs[o]
                        .symbol_by_index(i)
                        .ok()
                        .filter(|x| x.elf_symbol().st_type() != STT_SECTION),
                    _ => None,
                };
                let offset = match named {
                    Some(x) if x.is_local() => x.address(),
                    Some(x) => x
                        .name()
                        .ok()
                        .and_then(|n| globals.get(n))
                        .and_then(|g| objs[g.obj].symbol_by_index(g.idx).ok())
                        .map_or(0, |x| x.address()),
                    None => {
                        if after != 0 {
                            shifted_constants.insert(to);
                        }
                        (r.addend() as i128 + after) as u64
                    }
                };
                offsets.entry(to).or_default().insert(offset);
            }
        }
    }
    (offsets, shifted_constants)
}

fn piece_ends(
    s: &object::read::elf::ElfSection64<Endianness>,
    shifted_constants: &HashSet<SectionId>,
    o: usize,
) -> Option<Vec<usize>> {
    let h = s.elf_section_header();
    let d = s.data().ok()?;
    if !is_merged_data(h) {
        return None;
    }
    let entry = h.sh_entsize(LE) as usize;
    if h.sh_flags(LE).0 & SHF_STRINGS.0 != 0 {
        let mut ends: Vec<usize> = (0..d.len()).filter(|i| d[*i] == 0).map(|i| i + 1).collect();
        if ends.last() != Some(&d.len()) && !d.is_empty() {
            ends.push(d.len());
        }
        return (entry == 1).then_some(ends);
    }
    let splits_evenly = matches!(entry, 4 | 8 | 16 | 32)
        && s.align() <= entry as u64
        && d.len().is_multiple_of(entry);
    (splits_evenly && !shifted_constants.contains(&(o, s.index().0)))
        .then(|| (entry..=d.len()).step_by(entry).collect())
}

fn link(inputs: &[Input], entry: &str, pie: bool, keep: Keep) -> Result<Vec<u8>, String> {
    let base: u64 = if pie { 0 } else { 0x40_0000 };
    let mut lk = Linker {
        machine: None,
        objs: vec![],
        names: vec![],
        globals: BTreeMap::new(),
        undef: BTreeSet::new(),
    };
    let mut archs: Vec<Arch> = vec![];
    for inp in inputs {
        if inp.data.starts_with(b"!<arch>\n") {
            archs.push(Arch::new(inp)?);
        } else {
            lk.add(parse(&inp.data, &inp.name)?, inp.name.clone())?;
        }
    }
    // Pull archive members that define a still-undefined symbol, until nothing changes.
    // (A weak undefined reference never pulls a member; it resolves to 0 below.)
    loop {
        let mut any = false;
        for a in archs.iter_mut() {
            let mut want: Vec<(u64, String)> = lk
                .undef
                .iter()
                .filter(|n| !lk.globals.contains_key(*n))
                .filter_map(|n| a.idx.get(n).map(|&m| (m, n.clone())))
                .filter(|(m, _)| !a.taken.contains(m))
                .collect();
            want.sort();
            want.dedup_by_key(|w| w.0);
            for (m, n) in want {
                if lk.globals.contains_key(&n) {
                    continue; // an earlier member of this pass defined it
                }
                a.taken.insert(m);
                let (name, bytes) = a.get(m)?;
                lk.add(parse(bytes, &name)?, name)?;
                any = true;
            }
        }
        if !any {
            break;
        }
    }
    let Linker {
        machine,
        objs,
        names,
        globals,
        ..
    } = lk;
    let machine = machine.ok_or("nothing to link")?;

    // COMDAT groups: first copy of each signature wins.
    let mut seen = HashSet::new();
    let mut dropped: Vec<HashSet<usize>> = vec![HashSet::new(); objs.len()];
    for (o, f) in objs.iter().enumerate() {
        for c in f.comdats() {
            let n = c.name().map_err(|e| format!("{}: {e}", names[o]))?;
            if !seen.insert(n.to_string()) {
                dropped[o].extend(c.sections().map(|s| s.0));
            }
        }
    }
    if keep == Keep::OnlyWhatRuns {
        let unreachable = unreachable_sections(&objs, &globals, &dropped, entry);
        for (dropped, unreachable) in dropped.iter_mut().zip(unreachable) {
            dropped.extend(unreachable);
        }
    }
    let sec_of = |o: usize, i: usize| objs[o].section_by_index(SectionIndex(i)).unwrap();
    let (used_offsets, shifted_constants) = references_into_merged_data(&objs, &globals, &dropped);
    // Kept sections: class per (obj, section index), and per class in input order.
    let mut class: Vec<Vec<Option<Class>>> = vec![];
    let mut by: BTreeMap<Class, SecList> = BTreeMap::new();
    let mut remap: HashMap<(usize, usize), Remap> = HashMap::new();
    let mut eh_secs: SecList = vec![];
    // merged string groups: (bytes, dedup map, align), keyed by (flags, align)
    let mut strs: Vec<StrGroup> = vec![];
    let mut str_key: HashMap<(u64, u64), usize> = HashMap::new();
    // `.debug_*` passed through, concatenated per name: (name, bytes); members (o, si, group, off)
    let mut dbg: Vec<(String, Vec<u8>)> = vec![];
    let mut dbg_idx: HashMap<String, usize> = HashMap::new();
    let mut dbg_mem: Vec<(usize, usize, usize, u64)> = vec![];
    for (o, f) in objs.iter().enumerate() {
        let mut v = vec![None; f.sections().count() + 1];
        for s in f.sections() {
            let h = s.elf_section_header();
            let si = s.index().0;
            if dropped[o].contains(&si) {
                continue;
            }
            let (ty, fl) = (h.sh_type(LE), h.sh_flags(LE).0);
            let nm = s.name().unwrap_or("");
            let data = || s.data().map_err(|e| format!("{}: {e}", names[o]));
            if fl & SHF_ALLOC.0 == 0 {
                // shortcut: compressed (SHF_COMPRESSED) debug sections are dropped, not relocated
                if keep == Keep::Everything
                    && nm.starts_with(".debug_")
                    && fl & SHF_COMPRESSED.0 == 0
                    && ty == SHT_PROGBITS
                {
                    let g = *dbg_idx.entry(nm.to_string()).or_insert_with(|| {
                        dbg.push((nm.to_string(), vec![]));
                        dbg.len() - 1
                    });
                    let buf = &mut dbg[g].1;
                    buf.resize(align(buf.len() as u64, s.align()) as usize, 0);
                    dbg_mem.push((o, si, g, buf.len() as u64));
                    buf.extend_from_slice(data()?);
                }
                continue;
            }
            if nm == ".eh_frame" {
                eh_secs.push((o, si));
                v[si] = Some(Class::Ro);
                continue;
            }
            if let Some(ends) = piece_ends(&s, &shifted_constants, o) {
                let al = s.align();
                let g = *str_key.entry((fl, al)).or_insert_with(|| {
                    strs.push((vec![], BTreeMap::new(), al));
                    strs.len() - 1
                });
                let d = data()?;
                let used = used_offsets.get(&(o, si));
                let mut pieces = vec![];
                let mut at = 0;
                for end in ends {
                    let reach = if end == d.len() { u64::MAX } else { end as u64 };
                    let is_used = keep == Keep::Everything
                        || used.is_some_and(|u| u.range(at as u64..reach).next().is_some());
                    if is_used {
                        strs[g].1.insert(d[at..end].to_vec(), 0);
                    }
                    pieces.push((at as u64, (end - at) as u64, is_used.then_some(0)));
                    at = end;
                }
                remap.insert(
                    (o, si),
                    Remap {
                        anchor: 1 + g,
                        pieces,
                    },
                );
                v[si] = Some(Class::Ro);
                continue;
            }
            if let Some(c) = classify(nm, ty, fl) {
                v[si] = Some(c);
                by.entry(c).or_default().push((o, si));
            }
        }
        class.push(v);
    }
    for (buf, offsets, al) in &mut strs {
        for (piece, at) in offsets {
            buf.resize(align(buf.len() as u64, *al) as usize, 0);
            *at = buf.len() as u64;
            buf.extend_from_slice(piece);
        }
    }
    for (&(o, si), r) in &mut remap {
        let d = sec_of(o, si)
            .data()
            .map_err(|e| format!("{}: {e}", names[o]))?;
        for (at, len, out) in &mut r.pieces {
            if out.is_some() {
                *out = strs[r.anchor - 1]
                    .1
                    .get(&d[*at as usize..(*at + *len) as usize])
                    .copied();
            }
        }
    }
    for c in [Class::Init, Class::Fini] {
        if let Some(l) = by.get_mut(&c) {
            l.sort_by_key(|&(o, i)| prio(sec_of(o, i).name().unwrap_or("")));
        }
    }
    let list = |c: Class| by.get(&c).cloned().unwrap_or_default();

    // .eh_frame: keep every CIE and every FDE whose function section was kept; re-link the CIE
    // pointers of the FDEs that moved.
    let mut eh_buf: Vec<u8> = vec![];
    let mut nfde = 0u64;
    for &(o, si) in &eh_secs {
        let sec = sec_of(o, si);
        let d = sec.data().map_err(|e| format!("{}: {e}", names[o]))?;
        let bad = || format!("{}: malformed .eh_frame", names[o]);
        let mut dead = HashSet::new(); // offsets of pc_begin relocations into dropped sections
        for (off, r) in sec.relocations() {
            let t = match r.target() {
                RelocationTarget::Section(k) => Some(k.0),
                RelocationTarget::Symbol(x) => {
                    objs[o]
                        .symbol_by_index(x)
                        .ok()
                        .and_then(|s| match s.section() {
                            SymbolSection::Section(k) => Some(k.0),
                            _ => None,
                        })
                }
                _ => None,
            };
            if t.is_some_and(|k| class[o][k].is_none()) {
                dead.insert(off);
            }
        }
        let (mut pos, mut pieces, mut cie_new) = (0usize, vec![], HashMap::new());
        while pos + 4 <= d.len() {
            let len = u32::from_le_bytes(d[pos..pos + 4].try_into().unwrap()) as usize;
            if len == 0 {
                pos += 4;
                continue;
            }
            if len == 0xffff_ffff || pos + 8 > d.len() || pos + 4 + len > d.len() {
                return Err(bad());
            }
            let total = 4 + len;
            let id = u32::from_le_bytes(d[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let out = if id == 0 || !dead.contains(&(pos as u64 + 8)) {
                let new = eh_buf.len();
                eh_buf.extend_from_slice(&d[pos..pos + total]);
                if id == 0 {
                    cie_new.insert(pos, new);
                } else {
                    let cn = (pos + 4)
                        .checked_sub(id)
                        .and_then(|c| cie_new.get(&c))
                        .ok_or_else(bad)?;
                    let nid = (new + 4 - cn) as u32;
                    eh_buf[new + 4..new + 8].copy_from_slice(&nid.to_le_bytes());
                    nfde += 1;
                }
                Some(new as u64)
            } else {
                None
            };
            pieces.push((pos as u64, total as u64, out));
            pos += total;
        }
        remap.insert((o, si), Remap { anchor: 0, pieces });
    }
    let has_eh = !eh_buf.is_empty();
    if has_eh {
        eh_buf.extend_from_slice(&[0; 4]); // terminator
    }
    let hdr_size = if has_eh { 12 + 8 * nfde } else { 0 };
    let eh_size = eh_buf.len() as u64;

    // Address of a symbol that does not depend on the layout: is it absolute (0 for an unresolved
    // weak, SHN_ABS)? Everything else moves with the load base.
    let abs_sym = |o: usize, i: SymbolIndex| -> Result<bool, String> {
        let s = objs[o].symbol_by_index(i).map_err(|e| e.to_string())?;
        if s.is_local() {
            return Ok(matches!(s.section(), SymbolSection::Absolute));
        }
        let n = s.name().unwrap_or("");
        match globals.get(n) {
            Some(g) if g.common.is_some() => Ok(false),
            Some(g) => {
                let t = objs[g.obj]
                    .symbol_by_index(g.idx)
                    .map_err(|e| e.to_string())?;
                Ok(matches!(t.section(), SymbolSection::Absolute))
            }
            None if LD_NAMES.contains(&n) || (pie && n == "_DYNAMIC") => Ok(false),
            None if s.is_weak() => Ok(true),
            None => Err(format!(
                "undefined symbol `{n}` (referenced from {})",
                names[o]
            )),
        }
    };

    // GOT slots (one per symbol and kind; fixed order = first use). GOTPCRELX that can be turned
    // into a direct access (non-absolute target) gets no slot.
    let key = |o: usize, i: SymbolIndex| -> Result<String, String> {
        let s = objs[o].symbol_by_index(i).map_err(|e| e.to_string())?;
        Ok(if s.is_local() {
            format!("\0{o}:{}", i.0)
        } else {
            s.name().unwrap_or("").to_string()
        })
    };
    let mut got: Vec<(usize, SymbolIndex, bool)> = vec![];
    let mut got_idx: HashMap<(String, bool), usize> = HashMap::new();
    let mut relaxed: HashSet<(usize, usize, u64)> = HashSet::new();
    let mut nrel = 0u64; // RELATIVE dynamic relocations (static PIE)
    for &(o, i) in by.values().flatten() {
        let sec = sec_of(o, i);
        let d = sec.data().unwrap_or(&[]);
        for (off, r) in sec.relocations() {
            let RelocationFlags::Elf { r_type } = r.flags() else {
                continue;
            };
            let RelocationTarget::Symbol(s) = r.target() else {
                if pie && matches!(r_type, R_X86_64_64 | R_AARCH64_ABS64) {
                    nrel += 1;
                }
                continue;
            };
            match r_type {
                R_X86_64_64 | R_AARCH64_ABS64 if pie => nrel += !abs_sym(o, s)? as u64,
                R_X86_64_GOTPCRELX | R_X86_64_REX_GOTPCRELX
                    if !abs_sym(o, s)? && can_relax(d, off) =>
                {
                    relaxed.insert((o, i, off));
                }
                R_X86_64_GOTPCREL
                | R_X86_64_GOTTPOFF
                | R_X86_64_GOTPCRELX
                | R_X86_64_REX_GOTPCRELX
                | R_AARCH64_ADR_GOT_PAGE
                | R_AARCH64_LD64_GOT_LO12_NC
                | R_AARCH64_TLSIE_ADR_GOTTPREL_PAGE21
                | R_AARCH64_TLSIE_LD64_GOTTPREL_LO12_NC => {
                    let k = (key(o, s)?, holds_thread_offset(r_type));
                    if !got_idx.contains_key(&k) {
                        got_idx.insert(k.clone(), got.len());
                        got.push((o, s, k.1));
                        if pie && !k.1 {
                            nrel += !abs_sym(o, s)? as u64;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let nslots = got.len().max(1) as u64; // keeps the RW segment non-empty

    let has_tls = by.contains_key(&Class::Tdata) || by.contains_key(&Class::Tbss);
    // PHDR, 4 x LOAD, GNU_STACK, GNU_RELRO, [TLS], [DYNAMIC], [GNU_EH_FRAME]
    let phnum = 7 + has_tls as u64 + pie as u64 + has_eh as u64;
    let mut sec_addr: Vec<Vec<u64>> = class.iter().map(|v| vec![NONE; v.len()]).collect();
    let mut cur = 64 + 56 * phnum;
    let mut region: BTreeMap<Class, (u64, u64)> = BTreeMap::new();
    let tls_align = [Class::Tdata, Class::Tbss]
        .into_iter()
        .flat_map(&list)
        .map(|(o, i)| sec_of(o, i).align())
        .fold(1, u64::max);
    let mut segments = Segments {
        page: machine.largest_page(),
        starts_after_a_jump: vec![],
    };
    let mut put = |cur: &mut u64, c: Class, sec_addr: &mut Vec<Vec<u64>>| -> (u64, u64) {
        let start = *cur;
        let mut first = None;
        for (o, i) in list(c) {
            let s = sec_of(o, i);
            *cur = align(*cur, s.align());
            first.get_or_insert(*cur);
            sec_addr[o][i] = base + *cur;
            *cur += s.size();
        }
        let r = (first.unwrap_or(start), *cur);
        region.insert(c, r);
        r
    };
    let (mut rela_off, mut hdr_off, mut eh_off) = (0, 0, 0);
    if pie {
        cur = align(cur, 8);
        rela_off = cur;
        cur += 24 * nrel;
    }
    if has_eh {
        cur = align(cur, 4);
        hdr_off = cur;
        cur += hdr_size;
        cur = align(cur, 8);
        eh_off = cur;
        cur += eh_size;
    }
    let ro_first = put(&mut cur, Class::Ro, &mut sec_addr).0;
    let mut anchor_addr = vec![base + eh_off];
    for (buf, _, al) in &strs {
        cur = align(cur, *al);
        anchor_addr.push(base + cur);
        cur += buf.len() as u64;
    }
    let ro_end = cur;
    cur = segments.next(align(cur, CACHE_LINE));
    let text_start = cur;
    put(&mut cur, Class::Text, &mut sec_addr);
    let text_end = cur;
    cur = segments.next(align(cur, CACHE_LINE.max(tls_align)));
    let rw_start = cur;
    for c in [
        Class::Tdata,
        Class::Relro,
        Class::PreInit,
        Class::Init,
        Class::Fini,
    ] {
        put(&mut cur, c, &mut sec_addr);
    }
    let mut dyn_off = 0;
    if pie {
        cur = align(cur, 8);
        dyn_off = cur;
        cur += 16 * 7;
    }
    cur = align(cur, 8);
    let got_off = cur;
    cur += nslots * 8;
    let relro_file_end = cur;
    let relro_end = align(cur, segments.page);
    cur = segments.next(align(cur, CACHE_LINE));
    let data_start = cur;
    put(&mut cur, Class::Data, &mut sec_addr);
    let rw_file_end = cur;
    put(&mut cur, Class::Bss, &mut sec_addr);
    let mut common_addr = BTreeMap::new();
    for (n, g) in &globals {
        if let Some((size, al)) = g.common {
            cur = align(cur, al);
            common_addr.insert(n.clone(), base + cur);
            cur += size;
        }
    }
    let bss_end = cur;
    let tls_start = base + rw_start;
    let tdata_end = region[&Class::Tdata].1;
    let mut tcur = if by.contains_key(&Class::Tdata) {
        tdata_end - rw_start
    } else {
        0
    }; // offset inside the TLS block
    for (o, i) in list(Class::Tbss) {
        let s = sec_of(o, i);
        tcur = align(tcur, s.align());
        sec_addr[o][i] = tls_start + tcur;
        tcur += s.size();
    }
    let tls_memsz = tcur;
    let tls_filesz = if by.contains_key(&Class::Tdata) {
        tdata_end - rw_start
    } else {
        0
    };
    let tp_base = machine.thread_pointer(tls_start, tls_memsz, tls_align);
    // Remapped input sections point at their chunk; `.debug_*` at their offset in the merged section.
    for (k, r) in &remap {
        sec_addr[k.0][k.1] = anchor_addr[r.anchor];
    }
    for &(o, si, _, off) in &dbg_mem {
        sec_addr[o][si] = off;
    }

    // Linker-defined symbols (used only when no object defines the name).
    let got_addr = base + got_off;
    let mut ld: BTreeMap<&str, u64> = BTreeMap::new();
    for (a, b, c) in [
        (
            "__preinit_array_start",
            "__preinit_array_end",
            Class::PreInit,
        ),
        ("__init_array_start", "__init_array_end", Class::Init),
        ("__fini_array_start", "__fini_array_end", Class::Fini),
    ] {
        ld.insert(a, base + region[&c].0);
        ld.insert(b, base + region[&c].1);
    }
    for n in ["__executable_start", "__ehdr_start"] {
        ld.insert(n, base);
    }
    for n in ["etext", "_etext", "__etext"] {
        ld.insert(n, base + text_end);
    }
    for n in ["edata", "_edata", "__bss_start"] {
        ld.insert(n, base + rw_file_end);
    }
    for n in ["end", "_end", "__end"] {
        ld.insert(n, base + bss_end);
    }
    ld.insert("_GLOBAL_OFFSET_TABLE_", got_addr);
    if pie {
        ld.insert("_DYNAMIC", base + dyn_off);
    }

    // Address of input-section offset `off` (None: that piece was dropped).
    let taddr = |sec_addr: &Vec<Vec<u64>>, o: usize, i: usize, off: u64| -> Option<u64> {
        let Some(r) = remap.get(&(o, i)) else {
            return Some(sec_addr[o][i] + off);
        };
        let k = r.pieces.partition_point(|p| p.0 <= off).max(1) - 1;
        let p = r.pieces.get(k)?;
        Some(sec_addr[o][i] + p.2? + (off - p.0))
    };
    // Address of a symbol (for TLS symbols: virtual address inside the TLS image).
    let def_addr = |o: usize, i: SymbolIndex| -> Result<u64, String> {
        let s = objs[o].symbol_by_index(i).map_err(|e| e.to_string())?;
        match s.section() {
            SymbolSection::Section(si) => match sec_addr[o][si.0] {
                NONE => Err(format!(
                    "{}: symbol `{}` is in a dropped section",
                    names[o],
                    s.name().unwrap_or("")
                )),
                _ => taddr(&sec_addr, o, si.0, s.address()).ok_or_else(|| {
                    format!(
                        "{}: symbol `{}` is in a dropped piece",
                        names[o],
                        s.name().unwrap_or("")
                    )
                }),
            },
            SymbolSection::Absolute => Ok(s.address()),
            _ => Err(format!(
                "{}: unexpected symbol kind for `{}`",
                names[o],
                s.name().unwrap_or("")
            )),
        }
    };
    let addr = |o: usize, i: SymbolIndex| -> Result<u64, String> {
        let s = objs[o].symbol_by_index(i).map_err(|e| e.to_string())?;
        if s.is_local() {
            return def_addr(o, i);
        }
        let n = s.name().unwrap_or("");
        match globals.get(n) {
            Some(g) if g.common.is_some() => Ok(common_addr[n]),
            Some(g) => def_addr(g.obj, g.idx),
            None => match ld.get(n) {
                Some(&a) => Ok(a),
                None if s.is_weak() => Ok(0),
                None => Err(format!(
                    "undefined symbol `{n}` (referenced from {})",
                    names[o]
                )),
            },
        }
    };

    // Image: copy section bytes, fill the GOT, apply relocations.
    let mut img = vec![0u8; rw_file_end as usize];
    for &(o, i) in by.values().flatten() {
        if matches!(class[o][i], Some(Class::Bss | Class::Tbss)) {
            continue;
        }
        let d = sec_of(o, i)
            .data()
            .map_err(|e| format!("{}: {e}", names[o]))?;
        let at = (sec_addr[o][i] - base) as usize;
        img[at..at + d.len()].copy_from_slice(d);
    }
    if has_eh {
        img[eh_off as usize..(eh_off + eh_size) as usize].copy_from_slice(&eh_buf);
    }
    for (k, (buf, _, _)) in strs.iter().enumerate() {
        let at = (anchor_addr[1 + k] - base) as usize;
        img[at..at + buf.len()].copy_from_slice(buf);
    }
    let mut dynrel: Vec<(u64, u64)> = vec![]; // (vaddr, addend) of RELATIVE relocations
    let mut skip: HashSet<(usize, usize, u64)> = HashSet::new();
    for (n, &(o, i, tp)) in got.iter().enumerate() {
        let a = addr(o, i)?;
        let v = if tp { a.wrapping_sub(tp_base) } else { a };
        let at = got_off as usize + n * 8;
        img[at..at + 8].copy_from_slice(&v.to_le_bytes());
        if pie && !tp && !abs_sym(o, i)? {
            dynrel.push((got_addr + 8 * n as u64, v));
        }
    }
    for &(o, i) in by.values().flatten().chain(eh_secs.iter()) {
        let writable = !matches!(class[o][i], Some(Class::Ro | Class::Text));
        for (off, r) in sec_of(o, i).relocations() {
            let RelocationFlags::Elf { r_type } = r.flags() else {
                continue;
            };
            let Some(p_addr) = taddr(&sec_addr, o, i, off) else {
                continue; // inside a dropped FDE
            };
            if skip.contains(&(o, i, off)) {
                continue; // the __tls_get_addr call of a relaxed TLS sequence
            }
            let bias = bytes_after_the_field(r_type);
            let mut a = r.addend() as i128;
            let mut abs = false;
            let (s, sym) = match r.target() {
                RelocationTarget::Symbol(x) => {
                    abs = abs_sym(o, x)?;
                    let sy = objs[o].symbol_by_index(x).map_err(|e| e.to_string())?;
                    match sy.section() {
                        SymbolSection::Section(k)
                            if sy.elf_symbol().st_type() == STT_SECTION
                                && remap.contains_key(&(o, k.0)) =>
                        {
                            let t =
                                taddr(&sec_addr, o, k.0, (sy.address() as i128 + a + bias) as u64)
                                    .ok_or_else(|| {
                                        format!("{}: reference into a dropped piece", names[o])
                                    })?;
                            a = 0;
                            (t as i128 - bias, Some(x))
                        }
                        _ => (addr(o, x)? as i128, Some(x)),
                    }
                }
                RelocationTarget::Section(x) if remap.contains_key(&(o, x.0)) => {
                    let t = taddr(&sec_addr, o, x.0, (a + bias) as u64)
                        .ok_or_else(|| format!("{}: reference into a dropped piece", names[o]))?;
                    a = 0;
                    (t as i128 - bias, None)
                }
                RelocationTarget::Section(x) => (sec_addr[o][x.0] as i128, None),
                _ => (0, None),
            };
            let p = p_addr as i128;
            let slot = || -> Result<i128, String> {
                let k = (
                    key(o, sym.ok_or("GOT reloc without symbol")?)?,
                    holds_thread_offset(r_type),
                );
                Ok((got_addr + 8 * got_idx[&k] as u64) as i128)
            };
            let mut at = (p_addr - base) as usize;
            let g = got_addr as i128;
            if let Some(field) = aarch64::Field::of(r_type) {
                let target = match field.points_at() {
                    aarch64::PointsAt::Symbol if abs && s == 0 && field.is_branch() => p + 4,
                    aarch64::PointsAt::Symbol => s + a,
                    aarch64::PointsAt::GotSlot => slot()?,
                    aarch64::PointsAt::ThreadOffset => s + a - tp_base as i128,
                };
                let old = u32::from_le_bytes(img[at..at + 4].try_into().unwrap());
                let new = field.patched(old, target, p).ok_or_else(|| {
                    format!(
                        "{}: relocation type {r_type} overflows (value {target:#x})",
                        names[o]
                    )
                })?;
                img[at..at + 4].copy_from_slice(&new.to_le_bytes());
                continue;
            }
            if pie && !abs && matches!(r_type, R_X86_64_32 | R_X86_64_32S | R_AARCH64_ABS32) {
                return Err(format!(
                    "{}: relocation type {r_type} against a relocatable symbol cannot be used in a static PIE (compile with -fPIE)",
                    names[o]
                ));
            }
            // (value, width in bytes, signed?)
            let (v, w, signed): (i128, usize, bool) = match r_type {
                R_X86_64_NONE => continue,
                R_X86_64_64 | R_AARCH64_ABS64 => {
                    if pie && !abs {
                        if !writable {
                            return Err(format!(
                                "{}: a 64-bit address in a read-only section cannot be used in a static PIE (compile with -fPIE)",
                                names[o]
                            ));
                        }
                        dynrel.push((p_addr, (s + a) as u64));
                    }
                    (s + a, 8, false)
                }
                R_X86_64_PC32 | R_X86_64_PLT32 | R_AARCH64_PREL32 | R_AARCH64_PLT32 => {
                    (s + a - p, 4, true)
                }
                R_X86_64_32 | R_AARCH64_ABS32 => (s + a, 4, false),
                R_X86_64_32S => (s + a, 4, true),
                R_X86_64_PC64 | R_AARCH64_PREL64 => (s + a - p, 8, true),
                R_X86_64_GOTPCRELX | R_X86_64_REX_GOTPCRELX if relaxed.contains(&(o, i, off)) => {
                    let mut extra = 0;
                    match (img[at - 2], img[at - 1]) {
                        (0x8b, _) => img[at - 2] = 0x8d, // mov -> lea
                        (0xff, 0x15) => {
                            img[at - 2] = 0x67; // call *x(%rip) -> addr32 call x
                            img[at - 1] = 0xe8;
                        }
                        _ => {
                            img[at - 2] = 0xe9; // jmp *x(%rip) -> jmp x; nop
                            img[at + 3] = 0x90;
                            at -= 1;
                            extra = 1;
                        }
                    }
                    (s + a + extra - p, 4, true)
                }
                // TLS GD/LD -> LE (static link: the module is the executable itself)
                R_X86_64_TLSLD => {
                    if at < 3 || img[at - 3..at] != [0x48, 0x8d, 0x3d] || img[at + 4] != 0xe8 {
                        return Err(format!("{}: unrecognized TLS LD sequence", names[o]));
                    }
                    // data16 data16 data16 mov %fs:0,%rax
                    img[at - 3..at + 9].copy_from_slice(&[
                        0x66, 0x66, 0x66, 0x64, 0x48, 0x8b, 0x04, 0x25, 0, 0, 0, 0,
                    ]);
                    skip.insert((o, i, off + 5));
                    continue;
                }
                R_X86_64_TLSGD => {
                    if at < 4
                        || img[at - 4..at] != [0x66, 0x48, 0x8d, 0x3d]
                        || img[at + 4..at + 8] != [0x66, 0x66, 0x48, 0xe8]
                    {
                        return Err(format!("{}: unrecognized TLS GD sequence", names[o]));
                    }
                    // mov %fs:0,%rax; lea x@tpoff(%rax),%rax
                    img[at - 4..at + 12].copy_from_slice(&[
                        0x64, 0x48, 0x8b, 0x04, 0x25, 0, 0, 0, 0, 0x48, 0x8d, 0x80, 0, 0, 0, 0,
                    ]);
                    skip.insert((o, i, off + 8));
                    at += 8;
                    (s + a + 4 - tp_base as i128, 4, true)
                }
                R_X86_64_GOTPCREL
                | R_X86_64_GOTPCRELX
                | R_X86_64_REX_GOTPCRELX
                | R_X86_64_GOTTPOFF => (slot()? + a - p, 4, true),
                R_X86_64_DTPOFF32 => (s + a - tp_base as i128, 4, true),
                R_X86_64_DTPOFF64 => (s + a - tp_base as i128, 8, true),
                R_X86_64_GOTOFF64 => (s + a - g, 8, true),
                R_X86_64_GOTPC32 => (g + a - p, 4, true),
                R_X86_64_GOTPC64 => (g + a - p, 8, true),
                R_X86_64_TPOFF32 => (s + a - tp_base as i128, 4, true),
                R_X86_64_TPOFF64 => (s + a - tp_base as i128, 8, true),
                t => return Err(format!("{}: unsupported relocation type {t}", names[o])),
            };
            let ok = match (w, signed) {
                (4, true) => i32::try_from(v).is_ok(),
                (4, false) => u32::try_from(v).is_ok(),
                _ => true,
            };
            if !ok {
                return Err(format!(
                    "{}: relocation type {r_type} overflows (value {v:#x})",
                    names[o]
                ));
            }
            img[at..at + w].copy_from_slice(&v.to_le_bytes()[..w]);
        }
    }

    // `.debug_*`: relocate (code addresses; section-relative offsets) and keep. A reference into
    // dropped code reads 0.
    let mut dbg_relocs: Vec<(usize, u64, usize, i128)> = vec![]; // (group, offset, width, value)
    for &(o, si, g, base_off) in &dbg_mem {
        for (off, r) in sec_of(o, si).relocations() {
            let RelocationFlags::Elf { r_type } = r.flags() else {
                continue;
            };
            let a = r.addend() as i128;
            let t = match r.target() {
                RelocationTarget::Symbol(x) => addr(o, x).ok().map(|v| v as i128),
                RelocationTarget::Section(x) if remap.contains_key(&(o, x.0)) => {
                    taddr(&sec_addr, o, x.0, a as u64).map(|v| v as i128 - a)
                }
                RelocationTarget::Section(x) => Some(sec_addr[o][x.0])
                    .filter(|&v| v != NONE)
                    .map(i128::from),
                _ => None,
            };
            let (w, v) = match r_type {
                R_X86_64_NONE => continue,
                R_X86_64_64 | R_AARCH64_ABS64 => (8, t.map_or(0, |t| t + a)),
                R_X86_64_32 | R_X86_64_32S | R_AARCH64_ABS32 => (4, t.map_or(0, |t| t + a)),
                _ => continue, // e.g. DTPOFF64: left as is
            };
            dbg_relocs.push((g, base_off + off, w, v));
        }
    }
    for (g, off, w, v) in dbg_relocs {
        let at = off as usize;
        dbg[g].1[at..at + w].copy_from_slice(&v.to_le_bytes()[..w]);
    }

    // .eh_frame_hdr: sorted (function address, FDE address) table, read back from the relocated image.
    if has_eh {
        let (eh_addr, hdr_addr) = (base + eh_off, base + hdr_off);
        let eh = &img[eh_off as usize..(eh_off + eh_size) as usize];
        let bad = || "malformed .eh_frame after relocation".to_string();
        let (mut pos, mut cies, mut ents) = (0usize, HashMap::new(), vec![]);
        while pos + 8 <= eh.len() {
            let len = u32::from_le_bytes(eh[pos..pos + 4].try_into().unwrap()) as usize;
            if len == 0 {
                break;
            }
            let id = u32::from_le_bytes(eh[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if id == 0 {
                cies.insert(pos, cie_enc(&eh[pos..pos + 4 + len]).ok_or_else(bad)?);
            } else {
                let enc = *cies.get(&(pos + 4 - id)).ok_or_else(bad)?;
                let (f, sz) = (pos + 8, enc_size(enc).ok_or_else(bad)?);
                let raw = eh.get(f..f + sz).ok_or_else(bad)?;
                let val = match (enc & 0x0f, sz) {
                    (0x03, _) => u32::from_le_bytes(raw.try_into().unwrap()) as i64,
                    (0x0b, _) => i32::from_le_bytes(raw.try_into().unwrap()) as i64,
                    _ => i64::from_le_bytes(raw.try_into().unwrap()),
                };
                let loc = match enc & 0x70 {
                    0x10 => eh_addr as i64 + f as i64 + val,
                    0x00 => val,
                    0x30 => hdr_addr as i64 + val,
                    _ => return Err(bad()),
                };
                ents.push((loc, (eh_addr + pos as u64) as i64));
            }
            pos += 4 + len;
        }
        ents.sort();
        let mut h = vec![1, 0x1b, 0x03, 0x3b];
        h.extend_from_slice(&((eh_addr as i64 - (hdr_addr as i64 + 4)) as i32).to_le_bytes());
        h.extend_from_slice(&(ents.len() as u32).to_le_bytes());
        for (loc, fde) in ents {
            h.extend_from_slice(&((loc - hdr_addr as i64) as i32).to_le_bytes());
            h.extend_from_slice(&((fde - hdr_addr as i64) as i32).to_le_bytes());
        }
        if h.len() as u64 != hdr_size {
            return Err(bad());
        }
        img[hdr_off as usize..(hdr_off + hdr_size) as usize].copy_from_slice(&h);
    }
    // Dynamic section (static PIE): RELATIVE relocations + BIND_NOW.
    if pie {
        dynrel.sort();
        for (n, (at, add)) in dynrel.iter().enumerate() {
            let p = rela_off as usize + 24 * n;
            img[p..p + 8].copy_from_slice(&at.to_le_bytes());
            img[p + 8..p + 16].copy_from_slice(&machine.relative_relocation().to_le_bytes());
            img[p + 16..p + 24].copy_from_slice(&add.to_le_bytes());
        }
        let mut p = dyn_off as usize;
        for (tag, val) in [
            (DT_RELA.0 as u64, base + rela_off),
            (DT_RELASZ.0 as u64, 24 * dynrel.len() as u64),
            (DT_RELAENT.0 as u64, 24),
            (DT_RELACOUNT.0 as u64, dynrel.len() as u64),
            (DT_FLAGS.0 as u64, DF_BIND_NOW.0),
            (DT_FLAGS_1.0 as u64, DF_1_NOW.0 | DF_1_PIE.0),
            (0, 0),
        ] {
            img[p..p + 8].copy_from_slice(&tag.to_le_bytes());
            img[p + 8..p + 16].copy_from_slice(&val.to_le_bytes());
            p += 16;
        }
    }

    // Entry.
    let e = match globals.get(entry) {
        Some(g) if g.common.is_none() => def_addr(g.obj, g.idx)?,
        _ => return Err(format!("entry symbol `{entry}` is not defined")),
    };

    // Section header table.
    let mut shs: Vec<Sh> = vec![Sh::default()];
    let (fa, fw, fx, ft) = (SHF_ALLOC.0, SHF_WRITE.0, SHF_EXECINSTR.0, SHF_TLS.0);
    let mut add = |name: &str, ty: u32, fl: u64, (a, b): (u64, u64), al: u64, es: u64| {
        if b > a {
            shs.push(Sh {
                name: name.into(),
                ty,
                fl,
                addr: base + a,
                off: segments.file_offset(a),
                size: b - a,
                al,
                es,
                ..Sh::default()
            });
        }
    };
    let r = |c: Class| region[&c];
    if pie {
        add(
            ".rela.dyn",
            SHT_RELA.0,
            fa,
            (rela_off, rela_off + 24 * nrel),
            8,
            24,
        );
    }
    add(
        ".eh_frame_hdr",
        SHT_PROGBITS.0,
        fa,
        (hdr_off, hdr_off + hdr_size),
        4,
        0,
    );
    add(
        ".eh_frame",
        SHT_PROGBITS.0,
        fa,
        (eh_off, eh_off + eh_size),
        8,
        0,
    );
    add(".rodata", SHT_PROGBITS.0, fa, (ro_first, ro_end), 16, 0);
    add(".text", SHT_PROGBITS.0, fa | fx, r(Class::Text), 16, 0);
    add(
        ".tdata",
        SHT_PROGBITS.0,
        fa | fw | ft,
        r(Class::Tdata),
        8,
        0,
    );
    let tbss = (rw_start + tls_filesz, rw_start + tls_memsz);
    add(".tbss", SHT_NOBITS.0, fa | fw | ft, tbss, 8, 0);
    add(
        ".data.rel.ro",
        SHT_PROGBITS.0,
        fa | fw,
        r(Class::Relro),
        8,
        0,
    );
    add(
        ".preinit_array",
        SHT_PREINIT_ARRAY.0,
        fa | fw,
        r(Class::PreInit),
        8,
        8,
    );
    add(
        ".init_array",
        SHT_INIT_ARRAY.0,
        fa | fw,
        r(Class::Init),
        8,
        8,
    );
    add(
        ".fini_array",
        SHT_FINI_ARRAY.0,
        fa | fw,
        r(Class::Fini),
        8,
        8,
    );
    if pie {
        add(
            ".dynamic",
            SHT_DYNAMIC.0,
            fa | fw,
            (dyn_off, dyn_off + 16 * 7),
            8,
            16,
        );
    }
    add(
        ".got",
        SHT_PROGBITS.0,
        fa | fw,
        (got_off, got_off + nslots * 8),
        8,
        8,
    );
    add(".data", SHT_PROGBITS.0, fa | fw, r(Class::Data), 8, 0);
    add(
        ".bss",
        SHT_NOBITS.0,
        fa | fw,
        (r(Class::Bss).0, bss_end),
        8,
        0,
    );
    let shndx_of = |shs: &Vec<Sh>, n: &str| shs.iter().position(|s| s.name == n).map(|p| p as u16);
    // .tbss shares addresses with the data after it: fix the header (addr inside the TLS image).
    for s in shs.iter_mut().filter(|s| s.name == ".tbss") {
        s.addr = tls_start + tls_filesz;
    }

    // Symbols: locals first (hidden globals count as local), then globals.
    let shndx_class = |o: usize, si: usize| -> Option<u16> {
        let c = class[o][si]?;
        let n = if remap.get(&(o, si)).is_some_and(|r| r.anchor == 0) {
            ".eh_frame"
        } else {
            c.name()
        };
        shndx_of(&shs, n)
    };
    let sym_out = |o: usize, i: SymbolIndex, name: &str, bind: u8| -> Option<SymOut> {
        let s = objs[o].symbol_by_index(i).ok()?;
        let ty = s.elf_symbol().st_type();
        let (shndx, mut value) = match s.section() {
            SymbolSection::Section(si) => (shndx_class(o, si.0)?, def_addr(o, i).ok()?),
            SymbolSection::Absolute => (0xfff1, s.address()),
            _ => return None,
        };
        if ty == STT_TLS {
            value = value.wrapping_sub(tls_start);
        }
        Some(SymOut {
            name: name.to_string(),
            info: (bind << 4) | ty.0,
            shndx,
            value,
            size: s.size(),
        })
    };
    let mut loc: Vec<SymOut> = vec![];
    let mut glob: Vec<SymOut> = vec![];
    for (o, f) in objs.iter().enumerate() {
        for s in f.symbols() {
            let n = s.name().unwrap_or("");
            if s.is_local()
                && !n.is_empty()
                && !n.starts_with(".L")
                && matches!(
                    s.elf_symbol().st_type(),
                    STT_NOTYPE | STT_OBJECT | STT_FUNC | STT_TLS
                )
            {
                loc.extend(sym_out(o, s.index(), n, STB_LOCAL.0));
            }
        }
    }
    let bss_shndx = shndx_of(&shs, ".bss");
    for (n, g) in &globals {
        if let Some((size, _)) = g.common {
            if let Some(shndx) = bss_shndx {
                glob.push(SymOut {
                    name: n.clone(),
                    info: (STB_GLOBAL.0 << 4) | STT_OBJECT.0,
                    shndx,
                    value: common_addr[n],
                    size,
                });
            }
            continue;
        }
        let s = objs[g.obj]
            .symbol_by_index(g.idx)
            .map_err(|e| e.to_string())?;
        let hidden = matches!(s.elf_symbol().st_visibility(), STV_HIDDEN | STV_INTERNAL);
        let bind = match (hidden, g.weak) {
            (true, _) => STB_LOCAL.0,
            (_, true) => STB_WEAK.0,
            _ => STB_GLOBAL.0,
        };
        if let Some(x) = sym_out(g.obj, g.idx, n, bind) {
            if hidden {
                loc.push(x);
            } else {
                glob.push(x);
            }
        }
    }
    if keep == Keep::OnlyWhatRuns {
        loc.clear();
        glob.clear();
    }
    let mut strtab = vec![0u8];
    let mut symtab = vec![0u8; 24];
    for x in loc.iter().chain(glob.iter()) {
        symtab.extend_from_slice(&(strtab.len() as u32).to_le_bytes());
        strtab.extend_from_slice(x.name.as_bytes());
        strtab.push(0);
        symtab.push(x.info);
        symtab.push(0);
        symtab.extend_from_slice(&x.shndx.to_le_bytes());
        symtab.extend_from_slice(&x.value.to_le_bytes());
        symtab.extend_from_slice(&x.size.to_le_bytes());
    }
    let first_global = loc.len() as u32 + 1;

    // Non-loaded tail of the file.
    let mut out = segments.file_bytes(&img);
    for (name, buf) in &dbg {
        shs.push(Sh {
            name: name.clone(),
            ty: SHT_PROGBITS.0,
            off: out.len() as u64,
            size: buf.len() as u64,
            al: 1,
            ..Sh::default()
        });
        out.extend_from_slice(buf);
    }
    out.resize(align(out.len() as u64, 8) as usize, 0);
    let strtab_idx = shs.len() as u32 + 1;
    shs.push(Sh {
        name: ".symtab".into(),
        ty: SHT_SYMTAB.0,
        off: out.len() as u64,
        size: symtab.len() as u64,
        link: strtab_idx,
        info: first_global,
        al: 8,
        es: 24,
        ..Sh::default()
    });
    for s in shs.iter_mut().filter(|s| s.name == ".dynamic") {
        s.link = strtab_idx; // a string section, as tools expect
    }
    out.extend_from_slice(&symtab);
    shs.push(Sh {
        name: ".strtab".into(),
        ty: SHT_STRTAB.0,
        off: out.len() as u64,
        size: strtab.len() as u64,
        al: 1,
        ..Sh::default()
    });
    out.extend_from_slice(&strtab);
    let mut shstr = vec![0u8];
    let mut name_off = vec![0u32];
    let shstr_name = ".shstrtab";
    for s in shs
        .iter()
        .skip(1)
        .map(|s| s.name.as_str())
        .chain([shstr_name])
    {
        name_off.push(shstr.len() as u32);
        shstr.extend_from_slice(s.as_bytes());
        shstr.push(0);
    }
    shs.push(Sh {
        name: shstr_name.into(),
        ty: SHT_STRTAB.0,
        off: out.len() as u64,
        size: shstr.len() as u64,
        al: 1,
        ..Sh::default()
    });
    out.extend_from_slice(&shstr);
    out.resize(align(out.len() as u64, 8) as usize, 0);
    let shoff = out.len() as u64;
    for (k, s) in shs.iter().enumerate() {
        out.extend_from_slice(&name_off[k].to_le_bytes());
        out.extend_from_slice(&s.ty.to_le_bytes());
        for v in [s.fl, s.addr, s.off, s.size] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&s.link.to_le_bytes());
        out.extend_from_slice(&s.info.to_le_bytes());
        out.extend_from_slice(&s.al.to_le_bytes());
        out.extend_from_slice(&s.es.to_le_bytes());
    }

    // Headers.
    let mut h = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    for (v, w) in [
        (if pie { 3u64 } else { 2 }, 2), // ET_DYN / ET_EXEC
        (machine.number(), 2),
        (1, 4),
        (e, 8),
        (64, 8), // e_phoff
        (shoff, 8),
        (0, 4),
        (64, 2),
        (56, 2),
        (phnum, 2),
        (64, 2),
        (shs.len() as u64, 2),
        (shs.len() as u64 - 1, 2),
    ] {
        h.extend_from_slice(&v.to_le_bytes()[..w]);
    }
    let mut ph = |ty: ProgramType, fl: ProgramFlags, off: u64, fsz: u64, msz: u64, al: u64| {
        h.extend_from_slice(&ty.0.to_le_bytes());
        h.extend_from_slice(&fl.0.to_le_bytes());
        for v in [
            segments.file_offset(off),
            base + off,
            base + off,
            fsz,
            msz,
            al,
        ] {
            h.extend_from_slice(&v.to_le_bytes());
        }
    };
    ph(PT_PHDR, PF_R, 64, 56 * phnum, 56 * phnum, 8);
    let page = segments.page;
    ph(PT_LOAD, PF_R, 0, ro_end, ro_end, page);
    let tsz = text_end - text_start;
    ph(PT_LOAD, PF_R | PF_X, text_start, tsz, tsz, page);
    ph(
        PT_LOAD,
        PF_R | PF_W,
        rw_start,
        relro_file_end - rw_start,
        relro_end - rw_start,
        page,
    );
    ph(
        PT_LOAD,
        PF_R | PF_W,
        data_start,
        rw_file_end - data_start,
        bss_end - data_start,
        page,
    );
    if pie {
        ph(PT_DYNAMIC, PF_R | PF_W, dyn_off, 16 * 7, 16 * 7, 8);
    }
    if has_tls {
        ph(PT_TLS, PF_R, rw_start, tls_filesz, tls_memsz, tls_align);
    }
    if has_eh {
        ph(PT_GNU_EH_FRAME, PF_R, hdr_off, hdr_size, hdr_size, 4);
    }
    ph(PT_GNU_STACK, PF_R | PF_W, 0, 0, DEFAULT_THREAD_STACK, 16);
    ph(
        PT_GNU_RELRO,
        PF_R,
        rw_start,
        relro_end - rw_start,
        relro_end - rw_start,
        1,
    );
    out[..h.len()].copy_from_slice(&h);
    Ok(out)
}
