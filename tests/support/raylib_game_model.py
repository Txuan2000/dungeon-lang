#!/usr/bin/env python3
"""Model of `Game.update` in examples/raylib_game/src/main.dng (same rules, f32 steps of 3 px per frame at the fixed
1/60 s step used when DNG_DEMO_KEYS is set). It produced the expected lines of the 15 scenarios in
crates/dng/tests/milestones.rs; the real game was then run on windows-x64 and linux-x64-gnu to confirm them.
Not run by CI. `python3 tests/support/raylib_game_model.py` prints the scenarios the Rust test asserts.
Where the last hit of "game over" lands differs by a couple of frames between f32 builds (px 84 vs 90), so
the Rust test checks that scenario by state, not position. If the game rules change, change this model first, then the expected lines."""
import struct
f=lambda x: struct.unpack("f",struct.pack("f",x))[0]
def rects(a,b): return a[0]<b[0]+b[2] and a[0]+a[2]>b[0] and a[1]<b[1]+b[3] and a[1]+a[3]>b[1]
class G:
    def __init__(s): s.reset(); s.over=False; s.won=False
    def reset(s):
        s.px,s.py=f(390),f(210); s.hp=5; s.score=0; s.hurt=f(0); s.over=False; s.won=False
        s.coins=[[120,110,1],[320,330,1],[650,120,1],[720,350,1]]
        s.mon=[[f(180),f(100),34,34,f(75),1],[f(480),f(260),38,38,f(95),-1],[f(650),f(190),32,32,f(65),1]]
    def step(s,c):
        if s.over or s.won:
            if c=='r': s.reset()
            return
        dt=f(1)/f(60)
        if s.hurt>0: s.hurt-=dt
        sp=f(180)*dt
        if c=='L': s.px-=sp
        if c=='R': s.px+=sp
        if c=='U': s.py-=sp
        if c=='D': s.py+=sp
        s.px=min(max(s.px,f(0)),f(772)); s.py=min(max(s.py,f(0)),f(422))
        pr=(s.px,s.py,28,28)
        for m in s.mon:
            nx=m[0]+m[4]*dt*f(m[5])
            if nx<35: m[5]=1; m[0]=f(35)
            elif nx>765-m[2]: m[5]=-1; m[0]=f(765-m[2])
            else: m[0]=nx
            if s.hurt<=0 and rects(pr,(m[0],m[1],m[2],m[3])):
                s.hp-=1; s.hurt=f(1)
        for k in s.coins:
            if k[2] and rects(pr,(k[0]-8,k[1]-8,16,16)):
                k[2]=0; s.score+=10
        if s.hp<=0: s.hp=0; s.over=True
        if s.score==40: s.won=True
    def line(s): return f"score={s.score} hp={s.hp} px={int(s.px)} py={int(s.py)} over={str(s.over).lower()} won={str(s.won).lower()}"
def run(script):
    g=G()
    for c in script: g.step(c)
    return g


def scenarios():
    r = lambda c, n: c * n
    over = r("R", 19) + r("D", 11) + r("L", 2) + r("DL", 5) + r(".L.L.L", 45)
    win = r("D", 35) + r("L", 21) + r("R", 120) + r("U", 69) + r("L", 187)
    return {
        "left wall": r("L", 300), "right wall": r("R", 300), "top wall": r("U", 300), "bottom wall": r("D", 300),
        "no keys": r(".", 10), "R while playing": r("r", 5),
        "coin": r("D", 31) + r("L", 25), "monster hit": r("D", 14) + r(".", 100),
        "game over": over, "keys after game over": over + r("U", 50), "R after game over": over + "r",
        "play again": over + r("rL", 5) + r("L", 5),
        "win": win, "keys after win": win + r("U", 40), "R after win": win + "r",
    }


if __name__ == "__main__":
    for name, keys in scenarios().items():
        print(f"{name:22} {run(keys).line()}")
