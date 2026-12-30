#!/usr/bin/env python3
import argparse
import collections
import json
import os
import random
import re
import subprocess
import sys
import tempfile
import time

HELPERS = '''ref struct View:
    item: ref str
    rest: ref list[str]

struct Pair:
    name: str
    items: list[str]

fn mk(n: int) -> str:
    return f"chuoi so {n} du dai de luon nam tren heap"

fn first(xs: list[str]) -> ref str:
    return xs[0]

fn last(xs: list[str]) -> ref str:
    return xs[xs.len() - 1]

fn whole(xs: list[str]) -> ref list[str]:
    return xs

fn view(xs: list[str]) -> View:
    return View(item=first(xs), rest=whole(xs))

fn turn(v: View) -> View:
    return View(item=last(v.rest), rest=v.rest)

fn name_of(p: Pair) -> ref str:
    return p.name

fn items_of(p: Pair) -> ref list[str]:
    return p.items

fn probe(s: str) -> int:
    return 1 if s.contains("9 du") else 0

fn probe_list(xs: list[str]) -> int:
    var n = xs.len()
    for x in xs:
        n += probe(x)
    return n

fn probe_pair(p: Pair) -> int:
    return probe(p.name) + probe_list(p.items)

fn probe_view(v: View) -> int:
    return probe(v.item) + probe_list(v.rest)

fn probe_maybe(o: Option[list[str]]) -> int:
    match o:
        Some(xs) => return probe_list(xs)
        None => return 0

fn wipe(xs: inout list[str]) -> int:
    xs.clear()
    xs.push(mk(7))
    return 1

fn put(xs: inout list[str], s: str) -> int:
    xs.clear()
    xs.push(s)
    return probe(s)

fn swap_name(p: inout Pair, s: str) -> int:
    p.name = s + "!"
    return probe(s)

fn refill(p: inout Pair, xs: list[str]) -> int:
    p.items.clear()
    p.items.push(xs[0])
    return probe_list(xs)

fn eat(xs: owned list[str]) -> int:
    return probe_list(xs)

fn eat_pair(p: owned Pair) -> int:
    return probe_pair(p)

fn eat_both(a: owned list[str], b: owned list[str]) -> int:
    return probe_list(a) + probe_list(b)

fn both(a: str, b: str) -> int:
    return probe(a) + probe(b)

fn beside(a: str, b: int) -> int:
    return probe(a) + b

fn pour(a: inout list[str], b: inout list[str]) -> int:
    a.clear()
    let n = probe_list(b)
    b.push(mk(8))
    a.push(mk(n))
    return n

fn renew(xs: inout list[str]) -> str:
    xs.clear()
    xs.push(mk(6))
    return mk(5)

fn then(xs: inout list[str], f: fn() -> int) -> int:
    xs.clear()
    xs.push(mk(4))
    return f()

fn call(f: fn() -> int) -> int:
    return f() + f()

'''

WRONG = [
    ["eat({x})", "print(probe_list({x}))"],
    ["let {a} = first({x})", "wipe({x})", "print(probe({a}))"],
    ["let {a} = view({x})", "eat({x})", "print(probe_view({a}))"],
    ["let {a} = turn(view({x}))", "wipe({x})", "print(probe_view({a}))"],
    ["let {a} = view({x})", "let {b} = turn({a})", "wipe({x})", "print(probe_view({b}))"],
    ["put({x}, first({x}))"],
    ["put({x}, view({x}).item)"],
    ["beside(first({x}), wipe({x}))"],
    ["beside(first({x}), eat({x}))"],
    ["eat_both({x}, {x})"],
    ["for {a} in {x}:", "    wipe({x})", "    print(probe({a}))"],
    ["for _ in range(0, 2):", "    eat({x})"],
    ["let {a} = view({x})", "let {b} = fn() -> int: probe({a}.item)", "print({b}())"],
    ["let {b} = fn() -> int:", "    return wipe({x})", "print({b}())"],
    ["match first({x}):", "    {a} =>", "        wipe({x})", "        print(probe({a}))"],
    ["if {x}.len() > 0:", "    eat({x})", "wipe({x})"],
    ["let {a} = [mk(1)]", "wipe({a})"],
    ["pour({x}, {x})"],
    ["then({x}, fn() -> int: probe_list({x}))"],
    ["print(both(first({x}), {x}.remove(0)))"],
    ["print(first({x}) + renew({x}))"],
    ["print(whole({x})[wipe({x}) - 1])"],
    ["let {a} = (view({x}), wipe({x}))", "print(probe_view({a}.0))"],
    ["let {a} = first({x})", "eat({x})", "print(probe({a}))"],
    ["let {a} = first({x})", "let {b} = fn() -> int: probe({a})", "print({b}())"],
]

WRONG_FUNCTIONS = [
    ["fn {n}(xs: list[str]) -> ref str:", "    let y = [mk(1), mk(2)]", "    return y[0]"],
    ["fn {n}(xs: list[str]) -> ref str:", "    let y = xs", "    return first(y)"],
    ["fn {n}(xs: list[str]) -> View:", "    let y = [mk(1), mk(2)]", "    return view(y)"],
    ["fn {n}(xs: list[str]) -> View:", "    let y = Some(xs)", "    match y:", "        Some(z) => return view(z)", "        None => return view(xs)"],
]


def indent(lines):
    return ["    " + line for line in lines]


class Function:
    def __init__(self, r, name):
        self.r = r
        self.name = name
        self.fresh = 0
        self.loops = 0
        self.scope = []
        body = self.block(r.randint(4, 9), 2)
        self.lines = [f"fn {name}():"] + indent(body or ["pass"])

    def new(self, prefix):
        self.fresh += 1
        return f"{prefix}{self.fresh}"

    def pick(self, t, changing=False):
        found = [n for n, vt, mutable in self.scope if vt == t and (mutable or not changing)]
        return self.r.choice(found[-4:]) if found else None

    def text(self, depth=2):
        r = self.r
        options = [lambda: f"mk({r.randint(0, 99)})"]
        for t, form in [("str", "{}"), ("ref", "{}"), ("list", "first({})"), ("list", "{}[0]"), ("pair", "{}.name"), ("pair", "name_of({})"),
                        ("pair", "first({}.items)"), ("pair", "first(items_of({}))"), ("view", "{}.item"), ("view", "{}.rest[0]")]:
            name = self.pick(t)
            if name:
                options.append(lambda form=form, name=name: form.format(name))
        if depth:
            options.append(lambda: f"({self.text(depth - 1)} + {self.text(depth - 1)})")
        return r.choice(options)()

    def list(self, depth=2):
        r = self.r
        options = [lambda: f"[{self.text(1)}]", lambda: f"[{self.text(1)}, {self.text(0)}]"]
        for t, form in [("list", "{}"), ("list", "{}"), ("reflist", "{}"), ("pair", "{}.items"), ("pair", "items_of({})"), ("view", "{}.rest")]:
            name = self.pick(t)
            if name:
                options.append(lambda form=form, name=name: form.format(name))
        return r.choice(options)()

    def pair(self):
        name = self.pick("pair")
        if name and self.r.random() < 0.5:
            return name
        return f"Pair(name={self.text(1)}, items={self.list()})"

    def view(self):
        name = self.pick("view")
        if name and self.r.random() < 0.5:
            return f"turn({name})"
        owner = self.pick("list") or self.pick("reflist")
        pair = self.pick("pair")
        if pair and (not owner or self.r.random() < 0.3):
            return f"view({pair}.items)"
        return f"view({owner})" if owner else None

    def number(self, depth=2):
        r = self.r
        options = [lambda: str(r.randint(0, 9)), lambda: f"probe({self.text(1)})", lambda: f"probe_list({self.list(1)})", lambda: f"probe_pair({self.pair()})",
                   lambda: f"both({self.text(1)}, {self.text(1)})"]
        if depth:
            options.append(lambda: f"beside({self.text(1)}, {self.number(depth - 1)})")
            options.append(lambda: f"({self.number(depth - 1)} + {self.number(depth - 1)})")
        for t, changing, forms in [("list", True, ["wipe({})", "put({}, " + self.text(1) + ")"]), ("list", False, ["eat({})"]),
                                   ("pair", True, ["swap_name({}, " + self.text(1) + ")", "refill({}, " + self.list(1) + ")", "wipe({}.items)"]),
                                   ("pair", False, ["eat_pair({})"]), ("view", False, ["probe_view({})"]), ("maybe", False, ["probe_maybe({})"]),
                                   ("closure", False, ["{}()", "call({})"])]:
            name = self.pick(t, changing)
            if name:
                options += [lambda form=form, name=name: form.format(name) for form in forms]
        name = self.pick("list", True)
        if name:
            other = self.pick("list", True)
            options.append(lambda: f"pour({name}, {other})")
            options.append(lambda: f"then({name}, fn() -> int: {self.number(0)})")
            options.append(lambda: f"both({self.text(0)}, renew({name}))")
            options.append(lambda: f"probe({self.text(0)} + renew({name}))")
        if self.pick("list"):
            options.append(lambda: f"eat_both({self.list(0)}, {self.list(0)})")
        if depth:
            options.append(lambda: f"call(fn() -> int: {self.number(0)})")
        return r.choice(options)()

    def declare(self):
        r = self.r
        kind = r.choice(["str", "list", "list", "list", "pair", "pair", "view", "view", "ref", "reflist", "closure", "maybe"])
        word = r.choice(["let", "var", "var"])
        value = {"str": self.text, "list": self.list, "pair": self.pair, "view": self.view, "closure": lambda: f"fn() -> int: {self.number(1)}",
                 "maybe": lambda: r.choice(["Some({})".format(self.list()), "Some({})".format(self.list())])}
        if kind == "ref":
            owner = self.pick("list")
            value["ref"] = lambda: owner and f"first({owner})"
            word = "let"
        if kind == "reflist":
            owner = self.pick("pair")
            value["reflist"] = lambda: owner and f"items_of({owner})"
            word = "let"
        text = value[kind]()
        if not text:
            return []
        name = self.new(kind[0])
        note = ": Option[list[str]]" if kind == "maybe" else ""
        self.scope.append((name, kind, word == "var"))
        return [f"{word} {name}{note} = {text}"]

    def change(self):
        r = self.r
        forms = []
        for t, make in [("list", self.list), ("pair", self.pair), ("str", self.text), ("view", self.view), ("maybe", lambda: f"Some({self.list()})")]:
            name = self.pick(t, True)
            if name:
                forms.append((name + " = {}", make))
        name = self.pick("list", True)
        if name:
            forms += [(name + ".push({})", self.text), (name + "[0] = {}", self.text), (name + ".insert(0, {})", self.text), (name + ".extend({})", self.list)]
        name = self.pick("pair", True)
        if name:
            forms += [(name + ".name = {}", self.text), (name + ".items = {}", self.list), (name + ".items.push({})", self.text)]
        if not forms:
            return self.declare()
        form, make = r.choice(forms)
        text = make()
        return [form.format(text)] if text else []

    def block(self, count, depth):
        kept = len(self.scope)
        out = []
        for _ in range(count):
            out += self.statement(depth)
        del self.scope[kept:]
        return out

    def statement(self, depth):
        r = self.r
        pick = r.random()
        if pick < 0.40 or len(self.scope) < 2:
            return self.declare()
        if pick < 0.58:
            return self.change()
        if pick < 0.78 or not depth:
            return [f"print({self.number()})"]
        if pick < 0.84:
            lines = [f"if {self.number(1)} > {r.randint(0, 3)}:"] + indent(self.block(r.randint(1, 3), depth - 1) or ["pass"])
            if r.random() < 0.6:
                lines += ["else:"] + indent(self.block(r.randint(1, 3), depth - 1) or ["pass"])
            return lines
        if pick < 0.88:
            self.loops += 1
            body = self.block(r.randint(1, 3), depth - 1)
            if r.random() < 0.3:
                body += [f"if {self.number(0)} > 1:", f"    {r.choice(['break', 'continue', 'return'])}"]
            self.loops -= 1
            return [f"for _ in range(0, {r.randint(1, 3)}):"] + indent(body or ["pass"])
        if pick < 0.93:
            source = self.list()
            name = self.new("e")
            self.scope.append((name, "str", False))
            body = self.block(r.randint(1, 2), depth - 1) + [f"print(probe({name}))"]
            self.scope.remove((name, "str", False))
            return [f"for {name} in {source}:"] + indent(body)
        if pick < 0.97:
            source = self.pick("maybe")
            if not source:
                return self.declare()
            name = self.new("m")
            self.scope.append((name, "list", False))
            some = self.block(r.randint(1, 2), depth - 1) + [f"print(probe_list({name}))"]
            self.scope.remove((name, "list", False))
            none = self.block(1, depth - 1) or ["pass"]
            return [f"match {source}:", f"    Some({name}) =>"] + indent(indent(some)) + ["    None =>"] + indent(indent(none))
        return [f"if {self.number(0)} > 2:", "    return"]


def made_wrong(r, name, lines):
    how = r.randrange(len(WRONG) + len(WRONG_FUNCTIONS))
    if how >= len(WRONG):
        bad = WRONG_FUNCTIONS[how - len(WRONG)]
        return bad, lines + [""] + [line.format(n=name + "_bad") for line in bad]
    owners = [m.group(1) for line in lines if (m := re.match(r"    var (l\d+) = ", line))]
    tail = []
    if owners and r.random() < 0.8:
        x = r.choice(owners)
    else:
        x = "zz"
        tail = [f"var {x} = [mk(1), mk(2)]"]
    tail += [line.format(x=x, a="za", b="zb") for line in WRONG[how]]
    return WRONG[how], lines + indent(tail)


def program(functions):
    lines = HELPERS.split("\n")[:-1]
    where = {}
    for name, body in functions.items():
        for number in range(len(lines) + 1, len(lines) + len(body) + 2):
            where[number] = name
        lines += body + [""]
    lines += ["fn main():"] + indent([f"{name}()" for name in functions] or ["pass"])
    return "\n".join(lines) + "\n", where


def run(command, timeout, cwd):
    try:
        done = subprocess.run(command, capture_output=True, timeout=timeout, cwd=cwd, stdin=subprocess.DEVNULL)
        return done.returncode, done.stdout, done.stderr.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        return "timeout", b"", ""


class Checker:
    def __init__(self, options, work):
        self.options = options
        self.work = work
        self.reasons = collections.Counter()

    def write(self, name, functions):
        source, where = program(functions)
        path = os.path.join(self.work, name)
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(source)
        return path, where

    def errors(self, name, functions):
        path, where = self.write(name, functions)
        code, out, err = run([self.options.dg, "check", "--json", path], 120, self.work)
        if code == 0:
            return {}
        if code != 1 or not out.strip():
            raise Failure(f"dg check: {code}\n{err[:3000]}", path)
        found = {}
        for d in json.loads(out)["diagnostics"]:
            if d["severity"] == "error":
                if d["line"] not in where:
                    raise Failure(f"lỗi ngoài hàm sinh ra, dòng {d['line']}: {d['message']}", path)
                found.setdefault(where[d["line"]], d["message"])
        return found


class Failure(Exception):
    pass


def with_asan(options, path, work):
    code, source, err = run([options.dg, "emit-c", path], 120, work)
    if code != 0:
        return f"emit-c: {err[:1500]}"
    c, exe = os.path.join(work, "asan.c"), os.path.join(work, "asan.exe")
    with open(c, "wb") as f:
        f.write(b"#define DG_ALLOC_CHECK 1\n" + source)
    code, _, err = run(["gcc", "-std=c11", "-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-g", c, "-o", exe, "-lm", "-pthread"], 300, work)
    if code != 0:
        return f"gcc: {err[:1500]}"
    code, _, err = run([exe], 120, work)
    return None if code == 0 else f"exit {code}: {err[:3000]}"


def one_round(options, checker, seed, totals):
    r = random.Random(seed)
    functions = {}
    for n in range(options.functions):
        f = Function(r, f"c{n}")
        functions[f.name] = f.lines
    rejected = checker.errors("all.dg", functions)
    checker.reasons.update(re.sub(r"`[^`]*`", "`..`", m) for m in rejected.values())
    accepted = {name: body for name, body in functions.items() if name not in rejected}
    totals["accepted"] += len(accepted)
    totals["rejected"] += len(rejected)
    again = checker.errors("accepted.dg", accepted)
    if again:
        raise Failure(f"hàm được nhận lần đầu, bị từ chối khi đứng riêng: {again}", "accepted.dg")
    wrong, how = {}, {}
    for name, body in accepted.items():
        how[name], wrong[name] = made_wrong(r, name, body)
    caught = checker.errors("wrong.dg", wrong) if wrong else {}
    totals["wrong on purpose"] += len(wrong)
    missed = [name for name in wrong if name not in caught]
    if missed:
        raise Failure(f"cố ý sai mà vẫn được nhận: {[(name, how[name]) for name in missed]}", "wrong.dg")
    if options.asan and totals["rounds"] % options.asan == 0:
        problem = with_asan(options, os.path.join(checker.work, "accepted.dg"), checker.work)
        totals["asan"] += len(accepted)
        if problem:
            raise Failure(problem, "accepted.dg")
    totals["rounds"] += 1


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    p = argparse.ArgumentParser()
    p.add_argument("dg", help="a debug build: it also runs dg_ir::owncheck")
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--rounds", type=int, default=5)
    p.add_argument("--seconds", type=int)
    p.add_argument("--functions", type=int, default=60)
    p.add_argument("--asan", type=int, default=0, metavar="N", help="run every Nth round under ASan (gcc, Linux)")
    p.add_argument("--keep")
    p.add_argument("--reasons", action="store_true")
    options = p.parse_args()
    options.dg = os.path.abspath(options.dg)
    work = os.path.abspath(options.keep or tempfile.mkdtemp(prefix="dg-own-"))
    os.makedirs(work, exist_ok=True)
    checker = Checker(options, work)
    totals = collections.Counter()
    started = time.monotonic()
    seed = options.seed
    try:
        while time.monotonic() - started < options.seconds if options.seconds else seed < options.seed + options.rounds:
            one_round(options, checker, seed, totals)
            seed += 1
    except Failure as e:
        print(f"FAIL seed {seed} ({os.path.join(work, str(e.args[1]))})\n{e.args[0]}")
        return 1
    if options.reasons:
        for reason, n in checker.reasons.most_common():
            print(f"{n:6} {reason}")
    print(f"{dict(totals)} in {time.monotonic() - started:.0f}s")
    return 0 if totals["accepted"] and totals["rejected"] else 1


if __name__ == "__main__":
    sys.exit(main())
