#!/usr/bin/env python3
import argparse
import os
import random
import re
import subprocess
import sys
import tempfile
import time

INTS = {"i8": (-128, 127), "i16": (-32768, 32767), "i32": (-(2**31), 2**31 - 1), "int": (-(2**63), 2**63 - 1),
        "u8": (0, 255), "u16": (0, 65535), "u32": (0, 2**32 - 1), "u64": (0, 2**64 - 1)}
BACKENDS = {"clif": ["build"], "llvm": ["build", "--release"], "split": ["build", "--release", "--incremental=300"],
            "c": ["build", "--backend", "c"], "js": ["build", "--target", "js"],
            "copies": ["build", "-g"]}
WORDS = ["", "a", "Xin chào", "é", "z9", "tab\\t", "日本", "🙂", "0", "-12", "Zz"]


def block(lines):
    return ["    " + line for line in lines]


class Program:
    def __init__(self, seed, cases):
        self.r = random.Random(seed)
        self.cases = cases
        self.structs = {}
        self.enums = {}
        self.functions = []
        self.fresh = 0
        self.trying = False
        self.calm = self.r.choice([0.5, 0.95, 0.99])

    def name(self, prefix):
        self.fresh += 1
        return f"{prefix}{self.fresh}"

    def scalar(self):
        return self.r.choice(["int"] * 5 + list(INTS) + ["float", "float", "f32", "bool", "bool", "str", "str", "char"])

    def type(self, depth=2):
        pick = self.r.random()
        if depth == 0 or pick < 0.45:
            return self.scalar()
        if pick < 0.62:
            return ("list", self.type(depth - 1))
        if pick < 0.70:
            return ("dict", self.r.choice(["int", "str", "u8"]), self.type(depth - 1))
        if pick < 0.78:
            return ("tuple", self.type(depth - 1), self.type(depth - 1))
        if pick < 0.86:
            return ("option", self.type(depth - 1))
        if pick < 0.93 and self.structs:
            return ("struct", self.r.choice(list(self.structs)))
        if self.enums:
            return ("enum", self.r.choice(list(self.enums)))
        return "int"

    def show(self, t):
        if isinstance(t, str):
            return t
        if t[0] == "list":
            return f"list[{self.show(t[1])}]"
        if t[0] == "dict":
            return f"dict[{self.show(t[1])}, {self.show(t[2])}]"
        if t[0] == "tuple":
            return f"({self.show(t[1])}, {self.show(t[2])})"
        if t[0] == "option":
            return f"Option[{self.show(t[1])}]"
        return t[1]

    def literal(self, t):
        r = self.r
        if t in INTS:
            low, high = INTS[t]
            v = r.randint(0, 12) if r.random() < self.calm else r.choice([0, 1, 2, 3, 5, 7, 10, 63, high, high - 1, low, low + 1, r.randint(low, high), r.randint(0, 100), r.randint(0, 100)])
            v = max(low, min(high, v))
            text = "(-9223372036854775807 - 1)" if v == -(2**63) else f"({v})" if v < 0 else str(v)
            return text if t == "int" else self.typed(t, text)
        if t == "float":
            return r.choice(["0.0", "1.5", "(-2.25)", "0.1", "1e300", "(-0.0)", "3.0", "1e-310", "123456789.125", "1e16", "(0.0 / 1.0)", "2.5", "1e22"])
        if t == "f32":
            return r.choice(["0.5", "1.25", "0.1", "(-3.0)", "16777216.0", "1e30"]) + ".to_f32()"
        if t == "bool":
            return r.choice(["true", "false"])
        if t == "char":
            return r.choice(["'a'", "'Z'", "'0'", "'é'", "' '", "'🙂'"])
        return '"' + r.choice(WORDS) + '"'

    def typed(self, t, text):
        return f"as_{t}({text})"

    def aggregate(self, scope):
        fallible = [f for f in self.functions if f[2][0] == "option" and not any(m for _, _, m in f[1])]
        if not fallible:
            return ["pass"]
        earlier = [f"[{self.value('str', scope, 1)} + {self.literal('str')}]" for _ in range(self.r.randint(1, 2))]
        called = self.r.choice(fallible)
        last = f"{self.call(called, scope)}?"
        n = self.name("v")
        return [f"let {n} = ({', '.join(earlier + [last])})", f"print({n})"]

    def call(self, function, scope):
        name, params, _ = function
        return f"{name}({', '.join(self.value(pt, scope, 1) for _, pt, _ in params)})"

    def attempt(self, t, scope, depth):
        fallible = [f for f in self.functions if f[2] == ("option", t) and not any(m for _, _, m in f[1])]
        if not self.trying or depth <= 0 or not fallible or self.r.random() > 0.35:
            return None
        name, params, _ = self.r.choice(fallible)
        return f"{name}({', '.join(self.value(pt, scope, depth - 1) for _, pt, _ in params)})?"

    def inside(self, t, scope, depth):
        before, self.trying = self.trying, False
        text = self.value(t, scope, depth)
        self.trying = before
        return text

    def value(self, t, scope, depth):
        r = self.r
        tried = self.attempt(t, scope, depth)
        if tried:
            return tried
        if isinstance(t, str):
            return self.scalar_value(t, scope, depth)
        found = [n for n, (vt, _) in scope.items() if vt == t]
        if found and r.random() < 0.55:
            return r.choice(found)
        if depth <= 0:
            return self.empty(t, scope)
        kind = t[0]
        if kind == "list":
            pick = r.random()
            if pick < 0.12:
                a, b = r.randint(0, 2), r.randint(1, 3)
                return f"{self.receiver(t, scope, depth - 1)}.slice({a}, {b})"
            if pick < 0.24:
                p = self.name("e")
                inner = {**scope, p: (t[1], False)}
                return f"{self.receiver(t, scope, depth - 1)}.map(fn({p}): {self.inside(t[1], inner, depth - 1)})"
            if pick < 0.34:
                p = self.name("e")
                inner = {**scope, p: (t[1], False)}
                return f"{self.receiver(t, scope, depth - 1)}.filter(fn({p}): {self.inside('bool', inner, depth - 1)})"
            return f"list_{self.tag(t)}([{', '.join(self.value(t[1], scope, depth - 1) for _ in range(r.randint(1, 4)))}])"
        if kind == "dict":
            pairs = []
            for _ in range(r.randint(1, 3)):
                pairs.append(f"{self.value(t[1], scope, 0)}: {self.value(t[2], scope, depth - 1)}")
            return "{" + ", ".join(pairs) + "}"
        if kind == "tuple":
            return f"({self.value(t[1], scope, depth - 1)}, {self.value(t[2], scope, depth - 1)})"
        if kind == "option":
            return f"Some({self.value(t[1], scope, depth - 1)})" if r.random() < 0.6 else f"none_{self.tag(t)}()"
        if kind == "struct":
            fields = self.structs[t[1]]
            return f"{t[1]}(" + ", ".join(f"{n}={self.value(ft, scope, depth - 1)}" for n, ft in fields) + ")"
        variant, parts = r.choice(self.enums[t[1]])
        return variant + ("(" + ", ".join(self.value(p, scope, depth - 1) for p in parts) + ")" if parts else "")

    def receiver(self, t, scope, depth):
        found = [n for n, (vt, _) in scope.items() if vt == t]
        if found and self.r.random() < 0.8:
            return self.r.choice(found)
        return f"list_{self.tag(t)}([{', '.join(self.value(t[1], scope, depth - 1) for _ in range(3))}])"

    def tag(self, t):
        text = re.sub(r"[^A-Za-z0-9]+", "_", self.show(t)).strip("_").lower()
        self.tags.setdefault(text, t)
        return text

    def empty(self, t, scope):
        kind = t[0]
        if kind == "list":
            return f"list_{self.tag(t)}([])"
        if kind == "option":
            return f"none_{self.tag(t)}()"
        if kind == "dict":
            return f"dict_{self.tag(t)}()"
        if kind == "tuple":
            return f"({self.value(t[1], scope, 0)}, {self.value(t[2], scope, 0)})"
        if kind == "struct":
            return f"{t[1]}(" + ", ".join(f"{n}={self.value(ft, {}, 0)}" for n, ft in self.structs[t[1]]) + ")"
        variant, parts = self.enums[t[1]][0]
        return variant + ("(" + ", ".join(self.value(p, {}, 0) for p in parts) + ")" if parts else "")

    def reach(self, t, scope):
        out = []
        for n, (vt, _) in scope.items():
            if vt == t:
                out.append(n)
            elif isinstance(vt, tuple):
                if vt[0] == "struct":
                    out += [f"{n}.{f}" for f, ft in self.structs[vt[1]] if ft == t]
                elif vt[0] == "tuple":
                    out += [f"{n}.{i}" for i in (0, 1) if vt[i + 1] == t]
                elif vt[0] == "list" and vt[1] == t:
                    out.append(f"{n}[{self.r.randint(0, 2)}]")
                elif vt[0] == "option" and vt[1] == t:
                    out.append(f"{n}.unwrap_or({self.literal(t) if isinstance(t, str) else self.empty(t, {})})")
                elif vt[0] == "dict" and vt[2] == t:
                    out.append(f"{n}.get({self.literal(vt[1])}).unwrap_or({self.literal(t) if isinstance(t, str) else self.empty(t, {})})")
        return out

    def scalar_value(self, t, scope, depth):
        r = self.r
        found = self.reach(t, scope)
        if depth <= 0 or r.random() < 0.3:
            return r.choice(found) if found and r.random() < 0.75 else self.literal(t)
        sub = lambda kind: self.value(kind, scope, depth - 1)
        callable_functions = [f for f in self.functions if f[2] == t and not any(m for _, _, m in f[1])]
        if callable_functions and r.random() < 0.2:
            name, params, _ = r.choice(callable_functions)
            return f"{name}({', '.join(self.value(pt, scope, depth - 1) for _, pt, _ in params)})"
        if r.random() < 0.08:
            return f"({sub(t)} if {sub('bool')} else {sub(t)})"
        if t in INTS:
            pick = r.random()
            if pick < 0.5:
                op = r.choice(["+", "*", "/", "%", "&", "|", "^", "+", "-" if r.random() > self.calm or t[0] != "u" else "+"])
                right = sub(t)
                if op in "/%" and r.random() < 0.8:
                    right = self.typed(t, str(r.choice([1, 2, 3, 7, 100]))) if t != "int" else str(r.choice([1, 2, 3, 7, 100]))
                return f"({sub(t)} {op} {right})"
            if pick < 0.6:
                return f"({sub(t)} {r.choice(['<<', '>>'])} {self.typed(t, str(r.randint(0, 9))) if t != 'int' else r.randint(0, 66)})"
            if pick < 0.72:
                return f"{sub(t)}.wrapping_{r.choice(['add', 'sub', 'mul'])}({sub(t)})"
            if pick < 0.78 and t[0] != "u":
                return f"(-{sub(t)})"
            if pick < 0.82 and t[0] != "u":
                return f"{sub(t)}.abs()"
            if pick < 0.9:
                source = r.choice(list(INTS) + ["float", "f32"])
                if source != t:
                    return f"{sub(source)}.to_{t}()"
            if t == "int":
                kind = r.choice(["str", ("list", "int"), ("list", "str"), "char", "parse"])
                if kind == "parse":
                    return f"{sub('str')}.parse_int().unwrap_or({self.literal('int')})"
                return f"{sub(kind)}.to_int()" if kind == "char" else f"{self.value(kind, scope, depth - 1)}.len()"
            return self.literal(t)
        if t in ("float", "f32"):
            pick = r.random()
            if pick < 0.6:
                return f"({sub(t)} {r.choice(['+', '-', '*', '/', '%'])} {sub(t)})"
            if pick < 0.7:
                return f"{sub(t)}.{r.choice(['abs', 'sqrt'])}()"
            if pick < 0.8:
                return f"(-{sub(t)})"
            source = r.choice(["int", "u64", "i8", "f32" if t == "float" else "float"])
            return f"{sub(source)}.to_{t}()"
        if t == "bool":
            pick = r.random()
            if pick < 0.45:
                kind = self.scalar() if r.random() < 0.8 else self.type(1)
                ordered = isinstance(kind, str) and kind != "bool"
                op = r.choice(["==", "!=", "<", "<=", ">", ">="] if ordered else ["==", "!="])
                if isinstance(kind, tuple) and self.has_dict(kind):
                    return self.literal(t)
                return f"({self.value(kind, scope, depth - 1)} {op} {self.value(kind, scope, depth - 1)})"
            if pick < 0.75:
                return f"({sub(t)} {r.choice(['and', 'or'])} {sub(t)})"
            if pick < 0.85:
                return f"(not {sub(t)})"
            return f"{sub('str')}.{r.choice(['starts_with', 'ends_with', 'contains'])}({sub('str')})"
        if t == "char":
            return r.choice([self.literal(t), f"{sub('str')}.chars()[{r.randint(0, 1)}]"])
        pick = r.random()
        if pick < 0.4:
            return f"({sub(t)} + {sub(t)})"
        if pick < 0.7:
            named = list(scope)
            shown = r.choice(named) if named else "1"
            return f'f"<{{{shown}}}{r.choice(["", "|", " é "])}>"'
        if pick < 0.8:
            return f"{sub(t)}.trim()"
        if pick < 0.9:
            return f"{sub(t)}.replace({self.literal(t)}, {self.literal(t)})"
        return f"{sub(t)}.slice({r.randint(0, 1)}, {r.randint(0, 2)})"

    def without(self, scope, place):
        root = re.match(r"\w+", place).group()
        return {n: v for n, v in scope.items() if n != root}

    def frozen(self, scope, source):
        return {n: (t, mutable and not re.search(rf"\b{n}\b", source)) for n, (t, mutable) in scope.items()}

    def has_dict(self, t):
        if isinstance(t, str):
            return False
        if t[0] == "dict":
            return True
        if t[0] == "struct":
            return any(self.has_dict(ft) for _, ft in self.structs[t[1]])
        if t[0] == "enum":
            return any(self.has_dict(p) for _, parts in self.enums[t[1]] for p in parts)
        return any(self.has_dict(x) for x in t[1:])

    def writable(self, scope):
        out = []
        for n, (t, mutable) in scope.items():
            if not mutable:
                continue
            out.append((n, t))
            if isinstance(t, tuple):
                if t[0] == "struct":
                    out += [(f"{n}.{f}", ft) for f, ft in self.structs[t[1]]]
                elif t[0] == "tuple":
                    out += [(f"{n}.{i}", t[i + 1]) for i in (0, 1)]
                elif t[0] == "list":
                    out.append((f"{n}[{self.r.randint(0, 2)}]", t[1]))
        return out

    def statements(self, scope, depth, budget, loop, returns):
        out = []
        for _ in range(budget):
            out += self.statement(scope, depth, loop, returns)
        return out or ["pass"]

    def statement(self, scope, depth, loop, returns):
        r = self.r
        pick = r.random()
        places = self.writable(scope)
        if pick < 0.25 or not places:
            t = self.type()
            n = self.name("v")
            value = self.value(t, scope, 3)
            mutable = r.random() < 0.7
            scope[n] = (t, mutable)
            return [f"{'var' if mutable else 'let'} {n}: {self.show(t)} = {value}"]
        if pick < 0.45:
            place, t = r.choice(places)
            if t in INTS and r.random() < 0.5:
                return [f"{place} {r.choice(['+=', '-=', '*='])} {self.value(t, scope, 1)}"]
            return [f"{place} = {self.value(t, scope, 3)}"]
        if pick < 0.55:
            grow = [(p, t) for p, t in places if isinstance(t, tuple) and t[0] in ("list", "dict")]
            if not grow:
                return [f"print({self.value(self.type(1), scope, 2)})"]
            place, t = r.choice(grow)
            if t[0] == "dict":
                scope = self.without(scope, place)
                return [r.choice([f"{place}[{self.value(t[1], scope, 1)}] = {self.value(t[2], scope, 2)}",
                                  f"print({place}.remove({self.value(t[1], scope, 0)}), {place}.keys(), {place}.values())"])]
            scope = self.without(scope, place)
            return [r.choice([f"{place}.push({self.value(t[1], scope, 2)})", f"print({place}.pop())",
                              f"{place}.insert({r.randint(0, 2)}, {self.value(t[1], scope, 2)})",
                              f"print({place}.remove({r.randint(0, 1)}))", f"{place}.extend({self.value(t, scope, 1)})",
                              f"{place}.clear()"])]
        if pick < 0.63:
            changing = [f for f in self.functions if any(m for _, _, m in f[1])]
            if changing:
                name, params, _ = r.choice(changing)
                args, used = [], set()
                for _, pt, changes in params:
                    if not changes:
                        args.append(self.value(pt, {k: v for k, v in scope.items() if k not in used}, 2))
                        continue
                    options = [n for n, (vt, mutable) in scope.items() if mutable and vt == pt and n not in used]
                    if not options:
                        return [f"print({self.value(self.type(1), scope, 2)})"]
                    chosen = r.choice(options)
                    if any(re.search(rf"\b{chosen}\b", a) for a in args):
                        return [f"print({chosen})"]
                    used.add(chosen)
                    args.append(chosen)
                return [f"print({name}({', '.join(args)}))"]
        if pick < 0.75 or depth == 0:
            return [f"print({self.value(self.type(), scope, 3)}, {self.value(self.scalar(), scope, 2)})"]
        if pick < 0.84:
            out = [f"if {self.value('bool', scope, 2)}:"] + block(self.statements(dict(scope), depth - 1, r.randint(1, 3), loop, returns))
            if r.random() < 0.6:
                out += ["else:"] + block(self.statements(dict(scope), depth - 1, r.randint(1, 2), loop, returns))
            return out
        if pick < 0.94:
            inner = dict(scope)
            n = self.name("i")
            if r.random() < 0.5:
                inner[n] = ("int", False)
                head = f"for {n} in range({r.randint(0, 2)}, {r.randint(1, 5)}):"
            else:
                t = ("list", self.type(1))
                source = self.value(t, scope, 2)
                inner = self.frozen(inner, source)
                inner[n] = (t[1], False)
                head = f"for {n} in {source}:"
            return [head] + block(self.statements(inner, depth - 1, r.randint(1, 3), True, returns))
        options = [(n, t) for n, (t, _) in scope.items() if isinstance(t, tuple) and t[0] in ("option", "enum")]
        if options:
            n, t = r.choice(options)
            arms = [("Some", [t[1]]), ("None", [])] if t[0] == "option" else self.enums[t[1]]
            out = [f"match {n}:"]
            for variant, parts in arms:
                names = [self.name("m") for _ in parts]
                inner = {**self.frozen(scope, n), **{m: (pt, False) for m, pt in zip(names, parts)}}
                body = self.statements(inner, depth - 1, r.randint(1, 2), loop, returns)
                out += [f"    {variant}{'(' + ', '.join(names) + ')' if names else ''} =>"] + block(block(body))
            return out
        if loop and r.random() < 0.6:
            return [f"if {self.value('bool', scope, 1)}:", "    " + r.choice(["break", "continue"])]
        return [f"if {self.value('bool', scope, 1)}:", f"    return {self.value(returns, scope, 2)}"]

    def build(self):
        self.tags = {}
        r = self.r
        for _ in range(r.randint(1, 3)):
            n = self.name("S")
            fields = [(self.name("f"), self.type(1)) for _ in range(r.randint(1, 4))]
            self.structs[n] = fields
        for _ in range(r.randint(1, 2)):
            n = self.name("E")
            variants = [(self.name("K"), [self.type(1) for _ in range(r.randint(0, 2))]) for _ in range(r.randint(2, 4))]
            self.enums[n] = variants
        code = []
        for index in range(self.cases):
            for _ in range(2):
                params = [(self.name("p"), self.type(1), r.random() < 0.3) for _ in range(r.randint(0, 3))]
                returns = ("option", self.r.choice([self.scalar(), "str", "int", self.type(1)])) if r.random() < 0.5 else self.type(1)
                self.trying = returns[0] == "option"
                scope = {n: (t, changes) for n, t, changes in params}
                name = self.name("fn")
                body = self.statements(scope, 2, r.randint(1, 4), False, returns)
                if self.trying and r.random() < 0.5:
                    body += self.aggregate(scope)
                heads = [f"{n}: {'inout ' if changes else r.choice(['', '', 'owned '])}{self.show(t)}" for n, t, changes in params]
                code += [f"fn {name}({', '.join(heads)}) -> {self.show(returns)}:"] + block(body + [f"return {self.value(returns, scope, 3)}"]) + [""]
                self.functions.append((name, params, returns))
            self.trying = False
            scope = {}
            direct = [f for f in self.functions[-2:] if not any(m for _, _, m in f[1])]
            body = [f"print({self.call(f, scope)})" for f in direct]
            body += self.statements(scope, 3, r.randint(4, 9), False, "bool")
            code += [f"fn case{index}() -> bool:"] + block(body + [f"print({', '.join(scope) or 0})", "return true"]) + [""]
        head = ["import std.os", ""]
        for n, fields in self.structs.items():
            head += [f"struct {n}:"] + [f"    {f}: {self.show(t)}" for f, t in fields] + [""]
        for n, variants in self.enums.items():
            head += [f"enum {n}:"] + ["    " + v + (f"({', '.join(self.show(p) for p in parts)})" if parts else "") for v, parts in variants] + [""]
        for t in INTS:
            if t != "int":
                head += [f"fn as_{t}(x: {t}) -> {t}:", "    return x", ""]
        for tag, t in self.tags.items():
            shown = self.show(t)
            if t[0] == "list":
                head += [f"fn list_{tag}(xs: {shown}) -> {shown}:", "    return xs", ""]
            elif t[0] == "option":
                head += [f"fn none_{tag}() -> {shown}:", "    return None", ""]
            elif t[0] == "dict":
                head += [f"fn dict_{tag}() -> {shown}:", "    return {}", ""]
        main = ["fn main():", "    let which = os.args()[0].parse_int().unwrap_or(0)"]
        for index in range(self.cases):
            main += [f"    if which == {index}:", f"        print(case{index}())"]
        return "\n".join(head + code + main) + "\n"


def run(command, timeout, cwd):
    try:
        done = subprocess.run(command, capture_output=True, timeout=timeout, cwd=cwd, stdin=subprocess.DEVNULL)
        return done.returncode, done.stdout.replace(b"\r\n", b"\n"), done.stderr.replace(b"\r\n", b"\n")
    except subprocess.TimeoutExpired:
        return "timeout", b"", b""


def sanitized(options, path, out, work):
    code, c_source, err = run([options.dg, "emit-c", path], 60, work)
    if code != 0:
        return code, b"", err
    with open(out + ".c", "wb") as f:
        f.write(b"#define DG_ALLOC_CHECK 1\n" + c_source)
    windows = ["-target", "x86_64-windows-gnu"] if os.name == "nt" else []
    done = run([options.zig, "cc", *windows, "-std=c11", "-fno-strict-aliasing", "-g", "-O0", "-fsanitize=undefined",
                "-fno-sanitize-trap=undefined", out + ".c", "-o", out, *(["-lws2_32"] if windows else ["-lm", "-pthread"])], 300, work)
    os.remove(out + ".c")
    return done


def panic_lines(backend, err):
    return "\n".join(err.decode("utf-8", "replace").split("\n")[: 1 if backend == "js" else 2])


def one_program(options, seed, work):
    source = Program(seed, options.cases).build()
    path = os.path.join(work, f"p{seed}.dg")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(source)
    code, _, err = run([options.dg, "check", path], 60, work)
    text = err.decode("utf-8", "replace")
    if code != 0:
        if code != 1 or "panicked" in text:
            return "compiler-crash", [f"check exit {code}: {text[:600]}"], path
        return "rejected", [text[:400]], path
    programs = {}
    problems = []
    for backend in options.backends:
        out = os.path.join(work, f"p{seed}-{backend}" + (".js" if backend == "js" else ".exe" if os.name == "nt" else ""))
        if backend == "san":
            code, _, err = sanitized(options, path, out, work)
        else:
            code, _, err = run([options.dg, *BACKENDS[backend], path, "-o", out], 300, work)
        if code != 0:
            problems.append(f"{backend}: build exit {code}: {err.decode('utf-8', 'replace')[:600]}")
        else:
            programs[backend] = ["node", out] if backend == "js" else [out]
    panics = 0
    for case in range(options.cases):
        seen = {}
        for backend, command in programs.items():
            code, out, err = run([*command, str(case)], 30, work)
            seen[backend] = (code, out, panic_lines(backend, err))
        if not seen:
            break
        base_name = next(iter(seen))
        base = seen[base_name]
        panics += base[0] == 101
        if base[0] == 101 and base_name != "js" and "\n  tại " not in base[2]:
            problems.append(f"case {case}: {base_name} panics without a location: {describe(base)}")
        for backend, got in seen.items():
            same = got[0] == base[0] and got[1] == base[1] and (got[2] == base[2] if backend != "js" else got[2] == base[2].split("\n")[0])
            if not same:
                problems.append(f"case {case}: {base_name} {describe(base)} != {backend} {describe(got)}")
        if base[0] not in (0, 101):
            problems.append(f"case {case}: {base_name} exit {base[0]}")
    for backend, command in programs.items():
        os.remove(command[-1])
        symbols = os.path.splitext(command[-1])[0] + ".pdb"
        if os.path.exists(symbols):
            os.remove(symbols)
    return ("differs" if problems else f"ok {panics}"), problems, path


def describe(result):
    return f"[{result[0]}] {result[1].decode('utf-8', 'replace')[-160:]!r} {result[2][:200]!r}"


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    p = argparse.ArgumentParser()
    p.add_argument("dg")
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--count", type=int, default=10)
    p.add_argument("--seconds", type=int, help="keep going for this long instead of --count programs")
    p.add_argument("--cases", type=int, default=12)
    p.add_argument("--backends", default="copies,clif,llvm,split,c,san,js")
    p.add_argument("--keep")
    p.add_argument("--show", type=int, default=4)
    options = p.parse_args()
    options.dg = os.path.abspath(options.dg)
    options.backends = options.backends.split(",")
    options.zig = os.environ.get("DG_ZIG", os.path.expanduser("~/.dg/toolchain/zig-0.17.1/zig" + (".exe" if os.name == "nt" else "")))
    work = options.keep or tempfile.mkdtemp(prefix="dg-fuzz-")
    work = os.path.abspath(work)
    os.makedirs(work, exist_ok=True)
    totals = {"ok": 0, "rejected": 0, "differs": 0, "compiler-crash": 0}
    panics = 0
    started = time.monotonic()
    seed = options.seed - 1
    while time.monotonic() - started < options.seconds if options.seconds else seed + 1 < options.seed + options.count:
        seed += 1
        verdict, problems, path = one_program(options, seed, work)
        if verdict.startswith("ok"):
            panics += int(verdict.split()[1])
            verdict = "ok"
        totals[verdict] += 1
        if verdict == "ok":
            os.remove(path)
        else:
            print(f"{verdict} seed {seed} ({path})")
            for problem in problems[:options.show]:
                print("   ", problem.replace("\n", "\n        "))
            sys.stdout.flush()
    print(f"{totals}, {totals['ok'] * options.cases} runs agree on {','.join(options.backends)}, {panics} of them panicked")
    return 1 if totals["differs"] or totals["compiler-crash"] or not totals["ok"] else 0


if __name__ == "__main__":
    sys.exit(main())
