#!/usr/bin/env python3
import argparse
import itertools
import json
import math
import os
import random
import subprocess
import sys

BITS = {"i8": 8, "i16": 16, "i32": 32, "int": 64, "u8": 8, "u16": 16, "u32": 32, "u64": 64}
ARITHMETIC = ["+", "-", "*", "/", "%", "<<", ">>", "&", "|", "^"]


class Case:
    def __init__(self, source, proven, exact=True, inputs=None):
        self.source = source
        self.proven = proven
        self.exact = exact
        self.inputs = inputs


def limits(t):
    return (0, 2 ** BITS[t] - 1) if t[0] == "u" else (-(2 ** (BITS[t] - 1)), 2 ** (BITS[t] - 1) - 1)


def number(v):
    if v == -(2**63):
        return "(-9223372036854775807 - 1)"
    return f"({v})" if v < 0 else str(v)


def decimal(v):
    return f"({v:.1f})" if v == int(v) else f"({v:.340f})"


def function(name, params, ret, requires, ensures, body):
    lines = [f"fn {name}({params}) -> {ret}:"]
    lines += [f"    requires {q}" for q in requires]
    lines += [f"    ensures {e}" for e in ensures]
    lines += [f"    {line}" for line in body]
    return "\n".join(lines) + "\n"


def evaluate(t, op, a, b):
    low, high = limits(t)
    if op in "+-*":
        v = {"+": a + b, "-": a - b, "*": a * b}[op]
    elif op in "/%":
        if b == 0 or (low < 0 and a == low and b == -1):
            return None
        q = abs(a) // abs(b)
        q = q if (a < 0) == (b < 0) else -q
        v = q if op == "/" else a - b * q
    elif op in ("<<", ">>"):
        if not 0 <= b < BITS[t]:
            return None
        v = (a << b if op == "<<" else a >> b) & (2 ** BITS[t] - 1)
        if low < 0 and v > high:
            v -= 2 ** BITS[t]
    else:
        v = {"&": a & b, "|": a | b, "^": a ^ b}[op]
    return v if low <= v <= high else None


def edge(r, t):
    low, high = limits(t)
    values = [low, low + 1, high, high - 1, 0, 1, 2, 3, 7, high // 3, r.randint(low, high)]
    return r.choice(values + ([-1, -2, -7] if low < 0 else []))


def arithmetic_cases(r, new):
    for t, op in itertools.product(BITS, ARITHMETIC):
        a, b = edge(r, t), edge(r, t)
        if op in ("<<", ">>") and r.random() < 0.7:
            b = r.randint(0, BITS[t] - 1)
        v = evaluate(t, op, a, b)
        params, given = f"a: {t}, b: {t}", [f"a == {number(a)} and b == {number(b)}"]
        body = [f"return a {op} b"]
        if v is None:
            new(params, t, given, [], body, False)
            continue
        other = v + 1 if v < limits(t)[1] else v - 1
        new(params, t, given, [f"result == {number(v)}"], body, True)
        new(params, t, given, [f"result == {number(other)}"], body, False)


def conversion_cases(new):
    for t, u in itertools.permutations(BITS, 2):
        low = max(limits(t)[0], limits(u)[0])
        high = min(limits(t)[1], limits(u)[1])
        body = [f"return x.to_{u}()"]
        within = lambda a, b: [f"x >= {number(a)} and x <= {number(b)}"]
        same = [f"x != {number(high)} or result == {number(high)}"]
        new(f"x: {t}", u, within(low, high), same, body, True)
        if high < limits(t)[1]:
            new(f"x: {t}", u, within(low, high + 1), [], body, False)
        if low > limits(t)[0]:
            new(f"x: {t}", u, within(low - 1, high), [], body, False)
    for t in BITS:
        low, high = limits(t)
        wide = BITS[t] == 64 and low < 0
        first = float(low) if wide else math.nextafter(float(low - 1), math.inf)
        below = math.nextafter(first, -math.inf) if wide else float(low - 1)
        last, above = math.nextafter(float(high + 1), 0), float(high + 1)
        for a, b, fits in [(first, last, True), (below, last, False), (first, above, False)]:
            given = [f"x >= {decimal(a)} and x <= {decimal(b)}"]
            new("x: float", t, given, [], [f"return x.to_{t}()"], fits)


def number_cases(r, _count):
    cases = {}

    def new(params, ret, requires, ensures, body, proven):
        name = f"f{len(cases)}"
        requires = requires or ["true"]
        cases[name] = Case(function(name, params, ret, requires, ensures, body), proven)

    arithmetic_cases(r, new)
    conversion_cases(new)
    return "", cases


LIST_HELPERS = """struct P:
    ys: list[int]
    n: int

fn bump(p: inout P, v: int):
    p.n += v
    p.ys.push(v)

fn bump_slowly(p: inout P, v: int):
    p.ys.push(v)
    for i in range(0, 1):
        p.n += v

"""


class Lists:
    def __init__(self, r):
        self.r = r
        self.xs = [r.randint(-3, 3) for _ in range(r.randint(0, 4))]
        self.ys, self.p, self.n, self.sum = list(self.xs), [1, 2], 5, 0
        self.body = ["var ys = xs", "var p = P(ys=[1, 2], n=5)", "var s = 0"]
        self.exact, self.panics = True, False

    def index(self):
        if self.r.random() < 0.85:
            return self.r.randint(0, max(len(self.ys), 1))
        return self.r.randint(-1, 6)

    def step(self, j):
        v, k, ys = self.r.randint(-3, 3), self.index(), self.ys
        inside = 0 <= k < len(ys)
        kinds = "push pop insert remove set extend slice prefix contains all any clear field if inout loop"
        kind = self.r.choice(kinds.split())
        if kind == "push":
            self.body.append(f"ys.push({v})")
            ys.append(v)
        elif kind == "pop":
            self.body += [f"let q{j} = ys.pop()", f"match q{j}:"]
            self.body += ["    Some(e) => s += e * 2", "    None => s += 100"]
            self.sum += ys.pop() * 2 if ys else 100
        elif kind == "insert":
            self.body.append(f"ys.insert({k}, {v})")
            self.panics = not 0 <= k <= len(ys)
            ys.insert(k, v)
            self.exact = False
        elif kind == "remove":
            self.body.append(f"s += ys.remove({k})")
            self.panics = not inside
            self.sum += ys.pop(k) if inside else 0
            self.exact = False
        elif kind == "set":
            self.body.append(f"ys[{k}] = {v}")
            self.panics = not inside
            if inside:
                ys[k] = v
        elif kind == "extend":
            self.body.append("ys.extend(p.ys)")
            ys += self.p
            self.exact = False
        elif kind in ("slice", "prefix"):
            a = 0 if kind == "prefix" else self.r.randint(0, len(ys))
            self.body.append(f"ys = ys.slice({a}, {k})")
            self.panics = not a <= k <= len(ys)
            self.ys = ys[a : max(k, 0)]
        elif kind == "contains":
            self.body += [f"if ys.contains({v}):", "    s += 7"]
            self.sum += 7 if v in ys else 0
        elif kind == "all":
            self.body += [f"if ys.all(fn(e): e < {v} + s - s):", "    s += 11"]
            self.sum += 11 if all(e < v for e in ys) else 0
        elif kind == "any":
            self.body += [f"if ys.any(fn(e): e == {v} or e > 2):", "    s += 13"]
            self.sum += 13 if any(e == v or e > 2 for e in ys) else 0
        elif kind == "clear":
            self.body.append("ys.clear()")
            ys.clear()
        elif kind == "field":
            self.body += ["p.ys.push(s)", "p.n += p.ys[p.ys.len() - 1]", "p.ys[0] = p.n"]
            self.p.append(self.sum)
            self.n += self.sum
            self.p[0] = self.n
        elif kind == "if":
            self.body += [f"if ys.len() > {k}:", f"    ys[0] = {v}", "else:", f"    s += {v}"]
            if len(ys) <= k:
                self.sum += v
            elif ys:
                ys[0] = v
            else:
                self.panics = True
        else:
            self.body.append(f"{'bump' if kind == 'inout' else 'bump_slowly'}(p, {v})")
            self.exact &= kind == "inout"
            self.n += v
            self.p.append(v)


def list_cases(r, count):
    cases = {}
    for i in range(count):
        m = Lists(r)
        for j in range(r.randint(1, 5)):
            m.step(j)
            if m.panics:
                break
        about_p = r.random() < 0.3
        facts = [(len(m.ys), "result.ys.len()"), (m.sum, "result.n")]
        if m.ys:
            facts.append((m.ys[-1], f"result.ys[{len(m.ys) - 1}]"))
        if about_p:
            facts = [(len(m.p), "result.ys.len()"), (m.n, "result.n"), (m.p[-1], f"result.ys[{len(m.p) - 1}]")]
        value, term = r.choice(facts)
        right = r.random() < 0.65
        value += 0 if right else r.choice([1, -1])
        given = [f"xs.len() == {len(m.xs)}"] + [f"xs[{k}] == {number(v)}" for k, v in enumerate(m.xs)]
        body = m.body + ["return p" if about_p else "return P(ys=ys, n=s)"]
        source = function(f"f{i}", "xs: list[int]", "P", given, [f"{term} == {number(value)}"], body)
        cases[f"f{i}"] = Case(source, right and not m.panics, m.exact)
    return LIST_HELPERS, cases


LOOP_LISTS = [[], [7], [1, 2, 3], [0, -1, 5, 9, -8, 4]]


class Loops:
    def __init__(self, r):
        self.r = r
        self.vars = ["a", "b"]
        self.changing = []
        self.count = 0

    def atom(self):
        constants = [0, 1, 2, 5, 20, 100, 126, 127, -1, -3, -127]
        return self.r.choice(self.vars) if self.r.random() < 0.7 else number(self.r.choice(constants))

    def value(self):
        op = self.r.choice(["", "", "+", "-", "*", "/", "%", ">>"])
        return f"{self.atom()} {op} {self.atom()}" if op else self.atom()

    def test(self):
        one = lambda: f"{self.atom()} {self.r.choice(['<', '<=', '>', '>=', '==', '!='])} {self.atom()}"
        return f"{one()} {self.r.choice(['and', 'or'])} {one()}" if self.r.random() < 0.5 else one()

    def name(self):
        self.count += 1
        return f"v{self.count}"

    def block(self, depth):
        scope, changing, out = list(self.vars), list(self.changing), []
        for _ in range(self.r.randint(1, 3)):
            out += self.statement(depth)
        self.vars, self.changing = scope, changing
        return out

    def statement(self, depth):
        indent = lambda lines: ["    " + line for line in lines]
        kinds = "let assign bump bump index guarded guarded if while for return"
        kind = self.r.choice(kinds.split())
        v = self.name()
        if kind == "assign" and self.changing:
            return [f"{self.r.choice(self.changing)} = {self.value()}"]
        if kind == "bump" and self.changing:
            step = self.r.choice(["1", "1", "3", "10", self.atom()])
            return [f"{self.r.choice(self.changing)} {self.r.choice(['+=', '-='])} {step}"]
        if kind == "index":
            return [f"s = s.wrapping_add(xs[{self.atom()}.to_int()])"]
        if kind == "guarded":
            low, high = self.r.choice(["0", "1", "-1"]), self.r.choice(["", " + 1", " - 1"])
            shift = self.r.choice(["", "", " - 1", " + 1"])
            test = f"if {v} >= {low} and {v} < xs.len(){high}:"
            return [f"let {v} = {self.atom()}.to_int()", test, f"    s = s.wrapping_add(xs[{v}{shift}])"]
        if kind == "return":
            return [f"if {self.test()}:", f"    return {self.atom()}"]
        if kind == "if" and depth:
            out = [f"if {self.test()}:"] + indent(self.block(depth - 1))
            return out + (["else:"] + indent(self.block(depth - 1)) if self.r.random() < 0.6 else [])
        if kind == "while" and depth:
            step = self.r.choice([1, 1, 2])
            first = number(self.r.choice([0, 0, 1, -5, 100])) if self.r.random() < 0.7 else self.atom()
            out = [f"var {v}: i8 = {first}", f"while {v} {self.r.choice(['<', '<='])} {self.atom()}:"]
            if self.r.random() < 0.6:
                out.append(f"    invariant {v} {self.r.choice(['>=', '<='])} {self.atom()}")
            self.vars.append(v)
            inside = self.block(depth - 1)
            return out + indent(inside) + [f"    {v} += {step}"]
        if kind == "for" and depth:
            end = self.r.choice(["xs.len()", "xs.len()", "5", "xs.len() - 1", "xs.len() + 1"])
            shift = self.r.choice(["", "", " + 1", " - 1"])
            out = [f"for {v} in range({self.r.choice(['0', '1'])}, {end}):"]
            if self.r.random() < 0.5:
                out.append(f"    invariant {v} {self.r.choice(['>= 0', '<= xs.len()', '>= 1'])}")
            if self.r.random() < 0.6:
                out.append(f"    s = s.wrapping_add(xs[{v}{shift}])")
            return out + indent(self.block(depth - 1))
        out = [f"var {v}: i8 = {self.value()}"]
        self.vars.append(v)
        self.changing.append(v)
        return out


def loop_cases(r, count):
    cases = {}
    for i in range(count):
        m = Loops(r)
        requires = [m.test()] if r.random() < 0.6 else ["true"]
        if r.random() < 0.3:
            requires.append("a.to_int() < xs.len()")
        ensures = [f"result {r.choice(['<', '<=', '>', '>=', '!='])} {m.atom()}"] if r.random() < 0.5 else []
        body = ["var s = 0", "var t: i8 = 0"]
        m.vars.append("t")
        m.changing.append("t")
        for _ in range(r.randint(1, 3)):
            body += m.statement(2)
        body.append(f"return {m.value()}")
        source = function(f"f{i}", "a: i8, b: i8, xs: list[int]", "i8", requires, ensures, body)
        test = " and ".join(f"({q})" for q in requires)
        source += f"\nfn ok{i}(a: i8, b: i8, xs: list[int]) -> bool:\n    return {test}\n"
        cases[f"f{i}"] = Case(source, None, "while " not in source and "for " not in source)
    return "", cases


def call_cases(r, count):
    cases = {}
    for i in range(count):
        callee = Loops(r)
        given = ["b > 0", "a >= 0", "a.to_int() < xs.len()", "a < 20 and b < 20", callee.test()]
        requires = [r.choice(given)] if r.random() < 0.5 else []
        ensures = [f"result {r.choice(['<=', '>=', '!='])} {callee.atom()}"] if r.random() < 0.3 else []
        body = ["var s = 0"]
        for _ in range(r.randint(1, 2)):
            body += callee.statement(1)
        if r.random() < 0.3:
            body += ["s = s.wrapping_mul(3)"] * 60
        body.append(f"return {callee.value()}")
        source = function(f"g{i}", "a: i8, b: i8, xs: list[int]", "i8", requires, ensures, body)
        caller = Loops(r)
        args = f"{caller.atom()}, {caller.atom()}, xs"
        guard = caller.test()
        body = [f"if {guard}:", f"    return g{i}({args})", f"return {caller.atom()}"]
        source += "\n" + function(f"f{i}", "a: i8, b: i8, xs: list[int]", "i8", ["true"], ["result == result"], body)
        source += f"\nfn ok{i}(a: i8, b: i8, xs: list[int]) -> bool:\n    return true\n"
        cases[f"f{i}"] = Case(source, None, False)
    return "", cases


def program(helpers, cases, main):
    return helpers + "\n".join(c.source for c in cases) + f"\nfn main():\n{main}"


def run_dg(dg, *args):
    return subprocess.run([dg, *args], capture_output=True, text=True, encoding="utf-8")


def accepted_by_compiler(dg, path, helpers, cases):
    kept = dict(cases)
    while kept:
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(program(helpers, kept.values(), "    print(1)\n"))
        check = run_dg(dg, "check", path)
        if check.returncode == 0:
            return kept
        lines = open(path, encoding="utf-8").read().split("\n")
        wrong = set()
        for place in check.stderr.split("--> ")[1:]:
            at = int(place.split("\n")[0].rsplit(":", 2)[1])
            owner = next(line for line in reversed(lines[:at]) if line.startswith("fn "))
            wrong.add("f" + owner.split("(")[0][3:].lstrip("okfg"))
        if not wrong & kept.keys():
            sys.exit(f"{path}: {check.stderr[:800]}")
        kept = {n: c for n, c in kept.items() if n not in wrong}
    sys.exit(f"{path}: the compiler rejects every function")


def never_panics(dg, path, helpers, cases, names):
    main = f"    let lists: list[list[int]] = {LOOP_LISTS}\n    var s = 0\n    for xs in lists:\n"
    main += "        for i in range(-128, 128):\n            for j in range(-128, 128):\n"
    main += "                let a = i.to_i8()\n                let b = j.to_i8()\n"
    for n in names:
        main += f"                if ok{n[1:]}(a, b, xs):\n"
        main += f"                    s = s.wrapping_add({n}(a, b, xs).to_int())\n"
    main += '    print("END")\n'
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(program(helpers, [cases[n] for n in names], main))
    done = run_dg(dg, "run", path)
    return None if done.stdout.strip() == "END" else done.stderr[:800]


def compare(kind, cases, found):
    wrong, agreed, undecided = [], 0, 0
    for f in found:
        case = cases[f["name"]]
        proven = f["status"] in ("proven", "conditional")
        replays = {o.get("replay") for o in f["obligations"]}
        real = "panicked" in replays
        if case.proven is None:
            false_alarm = case.exact and "did_not_panic" in replays
            wrong += [f] if false_alarm else []
            agreed += proven or real
            undecided += not (proven or real)
        elif proven == case.proven and (proven or real):
            agreed += 1
        elif not case.exact and not proven and (case.proven or not real):
            undecided += 1
        else:
            wrong.append(f)
    for f in wrong[:5]:
        print(json.dumps(f, ensure_ascii=False, indent=1)[:2500])
        print(cases[f["name"]].source)
    print(f"{kind}: {len(found)} functions, {agreed} decided right, {undecided} undecided, {len(wrong)} wrong")
    return not wrong


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser()
    parser.add_argument("dg")
    parser.add_argument("work")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--only", choices=["numbers", "lists", "loops", "calls"])
    args = parser.parse_args()
    dg = os.path.abspath(args.dg)
    os.makedirs(args.work, exist_ok=True)
    os.chdir(args.work)
    kinds = {"numbers": (number_cases, 0), "lists": (list_cases, 200), "loops": (loop_cases, 120), "calls": (call_cases, 120)}
    good = True
    for seed in range(args.seed, args.seed + args.rounds):
        for kind, (make, count) in kinds.items():
            if args.only not in (None, kind):
                continue
            helpers, cases = make(random.Random(seed), count)
            path = f"{kind}_{seed}.dg"
            cases = accepted_by_compiler(dg, path, helpers, cases) if kind in ("loops", "calls") else cases
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(program(helpers, cases.values(), "    print(1)\n"))
            done = run_dg(dg, "verify", path, "--json")
            if not done.stdout.startswith("{"):
                sys.exit(f"{path}: {done.stderr[:2000]}")
            found = [f for f in json.loads(done.stdout)["functions"] if f["name"] in cases]
            good &= compare(f"{kind} (seed {seed})", cases, found)
            safe = [f["name"] for f in found if f["status"] == "proven"]
            if kind in ("loops", "calls") and safe:
                panic = never_panics(dg, f"run_{path}", helpers, cases, safe)
                if panic:
                    print(f"run_{path}: a proven function panics: {panic}")
                    good = False
    sys.exit(0 if good else 1)


main()
