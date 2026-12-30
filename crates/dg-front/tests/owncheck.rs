use dg_ast::{Severity, SourceMap};
use dg_front::{compile, compile_with, Loaders, Mode, TargetInfo};
use dg_ir::owncheck::check;
use dg_ir::{Builtin, Operand, Place, Program, Rvalue, Stmt};
use std::collections::BTreeMap;
use std::path::PathBuf;

const NOT_A_MEMORY_ERROR_ONCE_LOWERED: [&str; 22] = [
    "ms_borrow_in_kept_lambda",
    "ms_borrow_match_inside",
    "ms_channel_of_ref_struct",
    "ms_closure_captures_ref_result",
    "ms_group_stored_in_struct",
    "ms_inout_of_temporary",
    "ms_iter_assign_element",
    "ms_iter_clear",
    "ms_iter_dict_remove",
    "ms_iter_remove",
    "ms_ref_of_inout_param_then_push",
    "ms_refstruct_in_struct",
    "ms_thread_spawn_view",
    "ms_view_advanced_then_push",
    "ms_view_chain_then_clear",
    "ms_view_fn_as_value",
    "ms_view_of_field_then_assign",
    "ms_view_used_without_let",
    "ms_write_inside_dict_value",
    "ms_write_loop_variable",
    "ms_write_match_variable",
    "ms_write_ref_field",
];

const NOT_LOWERED_AS_WRITTEN: [&str; 2] = ["ms_spawn_mutates_capture", "ms_uninitialised_let"];

const OLD_HOLES: [&str; 10] = [
    "ms_borrow_arg_next_to_move",
    "ms_closure_captures_view",
    "ms_for_over_ref_call_then_mutate",
    "ms_group_escapes_scope",
    "ms_match_on_ref_call_then_mutate",
    "ms_ref_call_arg_inout_self",
    "ms_ref_call_arg_next_to_inout",
    "ms_ref_call_operand_next_to_inout",
    "ms_view_returned_from_match",
    "ms_view_tuple_with_change",
];

fn programs(dir: &str, start: &str) -> Vec<(String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    let mut all: Vec<(String, String)> = std::fs::read_dir(root.join(dir))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "dg"))
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(p).unwrap())
        })
        .filter(|(name, _)| name.starts_with(start))
        .collect();
    all.sort();
    all
}

fn linux() -> TargetInfo {
    TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    }
}

fn accepted(name: &str, src: &str) -> Option<Program> {
    let mut sm = SourceMap::default();
    let file = sm.add(name, src);
    let out = compile(&mut sm, file, &linux(), None).ok()?;
    Some(out.program)
}

fn reports_at_every_step(mut p: Program) -> Vec<String> {
    let mut found = vec![];
    let mut look = |step: &str, p: &Program| {
        for w in check(p).err().unwrap_or_default() {
            found.push(format!("{step}: {w}"));
        }
    };
    look("front end", &p);
    dg_ir::asynclower::lower(&mut p);
    look("async lowering", &p);
    dg_opt::optimize(&mut p);
    look("optimizer", &p);
    found
}

#[test]
fn accepted_programs_pass_the_second_check() {
    let all = programs("run", "");
    let mut seen = 0;
    let mut wrong: BTreeMap<String, String> = BTreeMap::new();
    std::thread::scope(|s| {
        let running: Vec<_> = all
            .chunks(all.len().div_ceil(4))
            .map(|part| {
                s.spawn(move || {
                    let compiled = part.iter().filter_map(|(name, src)| {
                        Some((name.clone(), reports_at_every_step(accepted(name, src)?)))
                    });
                    compiled.collect::<Vec<_>>()
                })
            })
            .collect();
        for (name, found) in running.into_iter().flat_map(|r| r.join().unwrap()) {
            seen += 1;
            wrong.extend(found.into_iter().map(|w| (w, name.clone())));
        }
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(seen > 200, "{seen}");
}

fn caught_despite_errors(name: &str, src: &str) -> Option<bool> {
    let mut sm = SourceMap::default();
    let file = sm.add(name, src);
    let loaders = Loaders::default();
    let out = compile_with(&mut sm, file, &linux(), loaders, Mode::DespiteErrors).ok()?;
    let rejected = |d: &dg_ast::Diag| d.severity == Severity::Error;
    assert!(out.warnings.iter().any(rejected), "{name}");
    Some(check(&out.program).is_err())
}

#[test]
fn programs_the_front_end_rejects_are_caught_again() {
    let (mut caught, mut missed) = (vec![], vec![]);
    for (name, src) in programs("fail", "ms_") {
        let found = std::panic::catch_unwind(|| caught_despite_errors(&name, &src));
        match found {
            Ok(Some(true)) => caught.push(name),
            Ok(_) => missed.push(name),
            Err(_) => {}
        }
    }
    let known = [
        &NOT_A_MEMORY_ERROR_ONCE_LOWERED[..],
        &NOT_LOWERED_AS_WRITTEN,
    ]
    .concat();
    missed.retain(|name| !known.contains(&name.as_str()));
    assert!(missed.is_empty(), "{missed:?}");
    assert!(caught.len() > 60, "{}", caught.len());
    for old in OLD_HOLES {
        assert!(caught.iter().any(|name| name == old), "{old}");
    }
}

#[derive(Clone, Copy, Debug)]
enum Break {
    KeepAfterMove,
    DropTwice,
    ForgetDrop,
    ShareWithoutCopy,
}

fn same(a: &Place, b: &Place) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

fn nothing_to_free(before: &[Stmt], p: &Place) -> bool {
    let last = before.iter().rev().find_map(|s| match s {
        Stmt::Assign(to, rv) if same(to, p) => Some(rv),
        _ => None,
    });
    matches!(last, Some(Rvalue::Zero(_) | Rvalue::Use(Operand::Const(_))))
}

fn leaves_loop(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Break => true,
        Stmt::If { then, els, .. } => leaves_loop(then) || leaves_loop(els),
        Stmt::Switch { cases, default, .. } => {
            leaves_loop(default) || cases.iter().any(|c| leaves_loop(&c.1))
        }
        _ => false,
    })
}

fn never_ends(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Return(_) | Stmt::Break | Stmt::Continue => true,
        Stmt::Eval(Rvalue::Builtin(b, ..)) => matches!(b, Builtin::Panic | Builtin::Unreachable),
        Stmt::If { then, els, .. } => never_ends(then) && never_ends(els),
        Stmt::Switch { cases, default, .. } => {
            never_ends(default) && cases.iter().all(|c| never_ends(&c.1))
        }
        Stmt::Loop(b) => !leaves_loop(b),
        _ => false,
    })
}

fn break_nth(body: &mut Vec<Stmt>, how: Break, n: &mut usize) -> bool {
    for i in 0..body.len() {
        let fits = match (how, &body[i]) {
            (Break::KeepAfterMove, Stmt::Assign(p, Rvalue::Zero(t))) => {
                !t.is_copy()
                    && i > 0
                    && matches!(&body[i - 1], Stmt::Assign(_, Rvalue::Use(Operand::Copy(from))) if same(from, p))
            }
            (Break::DropTwice, Stmt::Drop(_)) => true,
            (Break::ForgetDrop, Stmt::Drop(p)) => !nothing_to_free(&body[..i], p),
            (Break::ShareWithoutCopy, Stmt::Assign(_, Rvalue::Clone(_))) => true,
            _ => false,
        };
        if fits && *n == 0 {
            match (how, body[i].clone()) {
                (Break::DropTwice, again) => body.insert(i, again),
                (Break::ShareWithoutCopy, Stmt::Assign(to, Rvalue::Clone(from))) => {
                    body[i] = Stmt::Assign(to, Rvalue::Use(Operand::Copy(from)))
                }
                _ => {
                    body.remove(i);
                }
            }
            return true;
        }
        *n -= fits as usize;
        let nested: Vec<&mut Vec<Stmt>> = match &mut body[i] {
            Stmt::If { then, els, .. } => vec![then, els],
            Stmt::Loop(b) | Stmt::Contract(_, b) => vec![b],
            Stmt::Switch { cases, default, .. } => {
                let cases = cases.iter_mut().map(|c| &mut c.1);
                cases.chain([default]).collect()
            }
            _ => vec![],
        };
        for b in nested {
            if break_nth(b, how, n) {
                return true;
            }
        }
        if never_ends(&body[i..=i]) {
            return false;
        }
    }
    false
}

fn missed_breaks(good: &Program, how: Break) -> (usize, Vec<String>) {
    let (mut made, mut missed) = (0, vec![]);
    for nth in 0.. {
        let mut p = good.clone();
        let mut broken = vec![];
        for f in &mut p.funcs {
            if break_nth(&mut f.body, how, &mut nth.clone()) {
                broken.push(f.name.clone());
            }
        }
        if broken.is_empty() {
            break;
        }
        made += broken.len();
        let found = check(&p).err().unwrap_or_default();
        let is_caught = |f: &String| {
            let start = format!("hàm `{f}`");
            found.iter().any(|w| w.starts_with(&start))
        };
        broken.retain(|f| !is_caught(f));
        missed.extend(broken.into_iter().map(|f| format!("{how:?} {nth} {f}")));
    }
    (made, missed)
}

#[test]
fn programs_broken_on_purpose_are_caught() {
    let names = [
        "33_dungeon_sim",
        "90_json_roundtrip",
        "c30_last_use",
        "ms_closure_owned_capture",
        "ms_moves_by_path",
        "ms_thread_send_capture",
    ];
    for (name, src) in programs("run", "") {
        if !names.contains(&name.as_str()) {
            continue;
        }
        let good = accepted(&name, &src).unwrap();
        for how in [
            Break::KeepAfterMove,
            Break::DropTwice,
            Break::ShareWithoutCopy,
        ] {
            let (made, missed) = missed_breaks(&good, how);
            assert!(made > 0 && missed.is_empty(), "{name}: {missed:?}");
        }
        let (made, missed) = missed_breaks(&good, Break::ForgetDrop);
        assert!(
            missed.len() * 4 < made,
            "{name}: {} of {made}",
            missed.len()
        );
    }
}
