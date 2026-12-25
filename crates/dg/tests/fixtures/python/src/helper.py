import array

state = []

def remember(x):
    state.append(x)
    return len(state)

def echo(*a, **k):
    return [list(a), k]

def add(xs):
    return array.array("d", [x + 1 for x in xs])

def bad():
    raise ValueError("hỏng")

def loop():
    x = []
    x.append(x)
    return x

def odd():
    return object()

def leave():
    raise SystemExit(3)

def big():
    return 1 << 70
