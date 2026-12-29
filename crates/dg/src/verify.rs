use crate::{
    cdeps, enter_project_root, front, host_target, input_deps, inspect, load_input, lower_async,
    main_dir, pkg, python, source, toolchain, try_clif, Asked, Input, Target,
};
use dg_verify::{Finding, Report, Status, Verdict};
use serde_json::{json, Map, Value as Json};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const REPLAY: toolchain::Limits = toolchain::Limits {
    timeout_s: 5,
    memory_mb: 1024,
};

enum Replayed {
    Panicked(String),
    DidNotPanic,
    NotTried,
}

struct Checked {
    name: String,
    loc: String,
    report: Report,
    replayed: Vec<Replayed>,
}

impl Checked {
    fn proven(&self) -> bool {
        self.report.status() == Status::Proven
    }

    fn real_failures(&self) -> usize {
        let panicked = |r: &&Replayed| matches!(r, Replayed::Panicked(_));
        self.replayed.iter().filter(panicked).count()
    }
}

struct Proof {
    program: dg_ir::Program,
    checked: Vec<Checked>,
    skipped: Vec<(String, String)>,
}

pub fn run(args: &[String]) -> Result<ExitCode, Option<String>> {
    const USAGE: &str = "cách dùng: dg verify [file.dg] [--json] [--timeout ms]";
    let (mut file, mut as_json, mut timeout_ms) = (None, false, DEFAULT_TIMEOUT_MS);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => as_json = true,
            "--timeout" => {
                let ms = it.next().and_then(|v| v.parse().ok());
                timeout_ms = ms
                    .filter(|ms| *ms > 0)
                    .ok_or_else(|| Some("`--timeout` cần số mili giây lớn hơn 0".to_string()))?;
            }
            s if source::is_source(s) && file.is_none() => file = Some(s.to_string()),
            _ => return Err(Some(USAGE.into())),
        }
    }
    let target = host_target()?;
    enter_project_root(&file)?;
    let input = load_input(&file, target)?;
    let target = python::target_for(input.manifest.as_ref(), target);
    if let Some(m) = &input.manifest {
        cdeps::check_host_deps(m, target.name, target.name)?;
    }
    let (pkgs, mut env, _) = input_deps(&input)?;
    if let Some(m) = &input.manifest {
        python::setup(&mut env, m, target, &main_dir(&input))?;
    }
    let asked = Asked {
        c_notes: true,
        ..Asked::default()
    };
    let p = prove(&input, target, &env, &pkgs, asked, timeout_ms)?;
    match as_json {
        true => println!("{:#}", to_json(&p.program, &p.checked, &p.skipped)),
        false => print!("{}", to_text(&p.program, &p.checked, &p.skipped)),
    }
    Ok(ExitCode::from(u8::from(!all_proven(
        &p.checked, &p.skipped,
    ))))
}

pub fn before_build(
    input: &Input,
    target: &Target,
    env: &cdeps::CEnv,
    pkgs: &[pkg::Package],
) -> Result<(), Option<String>> {
    if !toolchain::has_solver() {
        eprintln!("cảnh báo: chưa có bộ giải cho máy này nên `--verify` không chứng minh được gì; vẫn build, các phép kiểm lúc chạy vẫn còn");
        return Ok(());
    }
    let asked = Asked {
        warned: true,
        ..Asked::default()
    };
    let p = prove(input, target, env, pkgs, asked, DEFAULT_TIMEOUT_MS)?;
    let all = p.checked.len() + p.skipped.len();
    if all_proven(&p.checked, &p.skipped) {
        eprintln!("kiểm chứng: {all}/{all} hàm được chứng minh");
        return Ok(());
    }
    eprint!("{}", to_text(&p.program, &p.checked, &p.skipped));
    let real: usize = p.checked.iter().map(Checked::real_failures).sum();
    if real > 0 {
        return Err(Some(format!(
            "không build: {real} điều kiện có phản ví dụ làm chương trình panic thật (xem ở trên); sửa thân hàm hoặc hợp đồng"
        )));
    }
    if all > 0 {
        let open = all - p.checked.iter().filter(|c| c.proven()).count();
        eprintln!("cảnh báo: {open}/{all} hàm chưa chứng minh được, không có phản ví dụ nào được xác nhận nên vẫn build; các phép kiểm lúc chạy vẫn còn. Thử thêm bằng `dg verify --timeout 60000`");
    }
    Ok(())
}

fn runs_here(target: &Target) -> Result<&Target, String> {
    let host = host_target()?;
    let same = host.os == target.os && host.arch == target.arch;
    Ok(if same { target } else { host })
}

fn prove(
    input: &Input,
    target: &Target,
    env: &cdeps::CEnv,
    pkgs: &[pkg::Package],
    asked: Asked,
    timeout_ms: u64,
) -> Result<Proof, Option<String>> {
    let (fe, _) = front(input, target, env, pkgs, dg_front::Mode::Verify, asked)?;
    let to_verify = fe
        .to_verify
        .ok_or_else(|| Some("lỗi nội bộ: thiếu chương trình để kiểm chứng".to_string()))?;
    let program = to_verify.program;
    let functions: Vec<usize> = to_verify.functions.iter().map(|(f, _)| *f).collect();
    let reports = match functions.is_empty() {
        true => vec![],
        false => {
            let solver = toolchain::ensure_solver()?;
            let share = toolchain::solver_share();
            if share.memory_mb < toolchain::SOLVER_MEMORY_MB {
                eprintln!(
                    "cảnh báo: máy còn ít RAM trống, bộ giải chỉ được dùng {} MB (bình thường {} MB); điều kiện nào cần nhiều hơn sẽ không kết luận được",
                    share.memory_mb,
                    toolchain::SOLVER_MEMORY_MB
                );
            }
            let solve = |s: &str| toolchain::solve(&solver, s, timeout_ms, share.memory_mb);
            dg_verify::verify(&program, &functions, &solve, share.at_once)?
        }
    };
    let mut checked: Vec<Checked> = reports
        .into_iter()
        .zip(&to_verify.functions)
        .map(|(report, (f, loc))| Checked {
            name: program.funcs[*f].name.clone(),
            loc: loc.clone(),
            replayed: report.findings.iter().map(|_| Replayed::NotTried).collect(),
            report,
        })
        .collect();
    let target = runs_here(target)?;
    let out = Path::new("build").join(target.name).join(format!(
        "{}-verify{}",
        input.stem,
        if target.os == "windows" { ".exe" } else { "" }
    ));
    replay(&program, &mut checked, &out, |p, out| {
        if !try_clif(p, target, env, &[], out, false)? {
            let c = dg_cgen::emit_c_debug(p);
            toolchain::compile_c(&c, out, target, false, env, &[])?;
        }
        Ok(())
    })?;
    Ok(Proof {
        program,
        checked,
        skipped: to_verify.never_instantiated,
    })
}

fn all_proven(checked: &[Checked], skipped: &[(String, String)]) -> bool {
    !checked.is_empty() && skipped.is_empty() && checked.iter().all(Checked::proven)
}

fn replay(
    program: &dg_ir::Program,
    checked: &mut [Checked],
    out: &Path,
    build: impl Fn(&dg_ir::Program, &Path) -> Result<(), Option<String>>,
) -> Result<(), Option<String>> {
    let mut at = vec![];
    let mut cases = vec![];
    for (c, one) in checked.iter().enumerate() {
        if !dg_verify::only_computes(program, one.report.func) {
            continue;
        }
        for (i, f) in one.report.findings.iter().enumerate() {
            if let (Verdict::Refuted(inputs), true) = (&f.verdict, f.can_be_replayed()) {
                let args: Vec<dg_verify::Value> = inputs.iter().map(|(_, v)| v.clone()).collect();
                at.push((c, i));
                cases.push((one.report.func, args));
            }
        }
    }
    if cases.is_empty() {
        return Ok(());
    }
    let given: Vec<_> = cases.iter().map(|(f, a)| (*f, a.as_slice())).collect();
    let mut p = dg_verify::replay_program(program, &given);
    lower_async(&mut p)?;
    build(&p, out)?;
    let exe: PathBuf =
        std::path::absolute(out).map_err(|e| Some(format!("{}: {e}", out.display())))?;
    let cwd = exe.parent().unwrap_or(Path::new("."));
    for (n, (c, i)) in at.into_iter().enumerate() {
        let r = toolchain::run_script_limited(&exe, cwd, &[n.to_string()], &[], &[], REPLAY)?;
        let own = format!("vi phạm `requires` của `{}`", checked[c].name);
        let panic = r.err.find("panic: ").map(|at| r.err[at + 7..].trim());
        checked[c].replayed[i] = match panic {
            Some(said) if r.code == 101 && !said.starts_with(&own) => Replayed::Panicked(
                said.lines()
                    .take(2)
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            _ => Replayed::DidNotPanic,
        };
    }
    Ok(())
}

fn to_json(p: &dg_ir::Program, checked: &[Checked], skipped: &[(String, String)]) -> Json {
    let mut functions: Vec<Json> = checked
        .iter()
        .map(|c| {
            let obligations = c.report.findings.iter().zip(&c.replayed);
            let obligations: Vec<Json> = obligations.map(|(f, r)| finding_json(p, f, r)).collect();
            let status = match c.report.status() {
                Status::Proven => "proven",
                Status::Conditional => "conditional",
                Status::Unproven => "unproven",
                Status::Unsupported => "unsupported",
            };
            json!({
                "name": c.name,
                "location": c.loc,
                "status": status,
                "unsupported": c.report.unsupported.as_ref().map(|r| &r.text),
                "unsupported_code": c.report.unsupported.as_ref().map(|r| r.code),
                "recursive": c.report.recursive,
                "never_returns": c.report.never_returns,
                "assumes_no_panic_in": c.report.taken_on_trust,
                "obligations": obligations,
            })
        })
        .collect();
    functions.extend(skipped.iter().map(|(name, loc)| {
        json!({
            "name": name,
            "location": loc,
            "status": "unsupported",
            "unsupported": GENERIC,
            "unsupported_code": "never_instantiated",
            "obligations": [],
        })
    }));
    json!({
        "schema": inspect::SCHEMA,
        "verified": all_proven(checked, skipped),
        "not_checked": ["termination", "stack_overflow", "out_of_memory"],
        "functions": functions,
    })
}

const GENERIC: &str = "hàm generic chưa có nơi nào gọi";

fn finding_json(p: &dg_ir::Program, f: &Finding, r: &Replayed) -> Json {
    let mut out = json!({ "message": f.what, "location": f.loc });
    match &f.verdict {
        Verdict::Proven => out["status"] = json!("proven"),
        Verdict::Unknown { out_of_memory } => {
            out["status"] = json!("unknown");
            out["reason"] = json!(match out_of_memory {
                true => "out_of_memory",
                false => "no_answer",
            });
        }
        Verdict::Refuted(inputs) => {
            let inputs = inputs
                .iter()
                .map(|(n, v)| (n.clone(), json!(v.text(&p.types))));
            out["status"] = json!(match r {
                Replayed::Panicked(_) => "refuted",
                _ => "unproven",
            });
            out["counterexample"] = Json::Object(inputs.collect::<Map<_, _>>());
            out["replay"] = json!(match r {
                Replayed::Panicked(_) => "panicked",
                Replayed::DidNotPanic => "did_not_panic",
                Replayed::NotTried => "not_tried",
            });
            if let Replayed::Panicked(said) = r {
                out["panic"] = json!(said);
            }
        }
    }
    out
}

fn to_text(p: &dg_ir::Program, checked: &[Checked], skipped: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut say = |line: String| {
        out.push_str(&line);
        out.push('\n');
    };
    for c in checked {
        let r = &c.report;
        if let Some(why) = &r.unsupported {
            say(format!(
                "CHƯA KIỂM ĐƯỢC  {} ({}): {}",
                c.name, c.loc, why.text
            ));
            continue;
        }
        let conditions = r.findings.len();
        say(match r.status() {
            Status::Proven => format!(
                "ĐÃ CHỨNG MINH   {} ({}): {conditions} điều kiện",
                c.name, c.loc
            ),
            Status::Conditional => format!(
                "CÒN GIẢ ĐỊNH    {} ({}): {conditions} điều kiện đúng, nếu giả định dưới đây đúng",
                c.name, c.loc
            ),
            _ => format!("CHƯA ĐẠT        {} ({})", c.name, c.loc),
        });
        for (f, replayed) in r.findings.iter().zip(&c.replayed) {
            let loc = f.loc.as_deref().unwrap_or(&c.loc);
            match &f.verdict {
                Verdict::Proven => {}
                Verdict::Unknown { out_of_memory } => {
                    let why = match out_of_memory {
                        true => "bộ giải hết bộ nhớ nên chưa kết luận được",
                        false => "bộ giải chưa kết luận được (thử `--timeout` lớn hơn)",
                    };
                    say(format!("  {loc}: {}\n    {why}", f.what));
                }
                Verdict::Refuted(inputs) => {
                    let inputs: Vec<String> = inputs
                        .iter()
                        .map(|(n, v)| format!("{n} = {}", v.text(&p.types)))
                        .collect();
                    say(format!("  {loc}: {}", f.what));
                    if !inputs.is_empty() {
                        say(format!("    phản ví dụ: {}", inputs.join(", ")));
                    }
                    say(match replayed {
                        Replayed::Panicked(said) => format!("    chạy thử: LỖI THẬT, panic: {said}"),
                        Replayed::DidNotPanic => "    chạy thử: không panic; có lẽ thiếu `invariant` ở vòng lặp hoặc `ensures` ở hàm được gọi".into(),
                        Replayed::NotTried => "    chưa chạy thử được với đầu vào này".into(),
                    });
                }
            }
        }
        if r.never_returns {
            say("  không đầu vào nào chạy tới cuối hàm: `requires` mâu thuẫn, hoặc hàm luôn panic hay lặp mãi".into());
        }
        if r.recursive {
            say("  có đệ quy: không kiểm được là nó dừng trước khi hết ngăn xếp".into());
        }
        if !r.taken_on_trust.is_empty() {
            say(format!(
                "  giả định chưa chứng minh, không panic: {}",
                r.taken_on_trust.join(", ")
            ));
        }
    }
    for (name, loc) in skipped {
        say(format!("CHƯA KIỂM ĐƯỢC  {name} ({loc}): {GENERIC}"));
    }
    let all = checked.len() + skipped.len();
    say(match all {
        0 => "không có hàm nào mang `requires`, `ensures`, `invariant` hoặc `@no_panic`, nên chưa có gì được chứng minh".into(),
        _ => {
            const LIMITS: &str = "không kiểm: hàm có kết thúc hay không, hết ngăn xếp, hết bộ nhớ";
            let count = |s: Status| checked.iter().filter(|c| c.report.status() == s).count();
            let proven = format!(
                "kết quả: {}/{all} hàm được chứng minh",
                count(Status::Proven)
            );
            match count(Status::Conditional) {
                0 => format!("{proven}\n{LIMITS}"),
                n => format!("{proven}, {n} hàm còn dựa trên giả định\n{LIMITS}"),
            }
        }
    });
    out
}
