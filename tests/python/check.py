import sys

# Dungeon prints go straight to C stdio; UTF-8 because Windows consoles/CI default to a legacy code page
sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
sys.path.insert(0, sys.argv[1])
import fast_sum as m

print(m.fast_sum([1.5, 2.5, 3.0]))
print(m.fast_sum([]))
print(m.shout("xin chào"))
print(m.fib(50))
print(m.evens([1, 2, 3, 4, 10]))
print(m.is_even(7), m.is_even(8))
print(m.join_words(["a", "bc"]))
print(m.greet("Dung"))


def err(f, *a):
    try:
        f(*a)
    except Exception as e:  # noqa: BLE001
        print(type(e).__name__)


err(m.fib, "x")
err(m.fib, 2**70)
err(m.fib)
err(m.fib, 1, 2)
err(m.fast_sum, 5)
err(m.fast_sum, ["a"])
err(m.shout, 5)


try:
    m.boom(0)
except RuntimeError as e:
    print("RuntimeError", e)
print(m.boom(5))
print(m.shout("😀" * 3))
print(m.join_words(["é", "ü"]))
err(m.shout, "\ud800")
err(m.join_words, ["a", "\ud800"])
print(m.shout("end"))

print(m.count_vals({"a": 1, "b": 2}), m.count_vals({}))
print(m.invert({1: "x", 2: "y"}))
print(m.swap((1, "z")))
print(m.grid([[1, 2], [3], []]))
print(m.half(4), m.half(3))
print(m.maybe_len(None), m.maybe_len("héé"))
p = m.mk("dung")
print(p)
print(m.bump(p))
err(m.count_vals, {"a": "x"})
err(m.count_vals, [1])
err(m.swap, (1,))
err(m.swap, [1, "a"])
err(m.bump, {"name": "a"})
err(m.bump, dict(p, extra=1))
err(m.grid, [[1], ["x"]])
try:
    m.bump(dict(p, extra=1))
except TypeError as e:
    print(e)
q = dict(p)
del q["pos"]
try:
    m.bump(q)
except TypeError as e:
    print(e)
for _ in range(100):
    try:
        m.crash(["a", "b"], {"k": [1, 2]}, 0)
    except RuntimeError as e:
        last = str(e)
print(last)
print(m.crash(["a", "b"], {}, 5))
