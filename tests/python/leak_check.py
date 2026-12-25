import sys

sys.path.insert(0, sys.argv[1])
import leak as m

args = ("hello", ["a" * 40, "b"], {"k": [1, 2], "j": []}, (1, "tt"), "opt", {"name": "n", "tags": ["x"], "score": None})
assert m.crash(*args, 1) == 21 + 2 + 2 + 1
base = m._dg_live_allocs()
for i in range(100_000):
    try:
        m.crash(*args, 0)
    except RuntimeError as e:
        assert str(e).startswith("panic: chia cho 0\n  tại "), e
    else:
        raise AssertionError("no panic")
for i in range(2_000):
    try:
        m.crash_in_scope("s" * 40, 0)
    except RuntimeError as e:
        assert str(e).startswith("panic: chia cho 0\n  tại "), e
    else:
        raise AssertionError("no panic")
for i in range(2_000):
    try:
        m.give_to_busy_cell("s" * 40, i % 2 == 0)
    except RuntimeError as e:
        assert "đang được cập nhật" in str(e), e
    else:
        raise AssertionError("no panic")
assert m.crash_in_scope("s" * 40, 5) == 41 * 200 + 100 + 2
print("growth", m._dg_live_allocs() - base)
