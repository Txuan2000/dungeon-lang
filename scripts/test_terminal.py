#!/usr/bin/env python3
"""std.term on a real terminal (ConPTY on Windows, a pty elsewhere): python scripts/test_terminal.py DG [js]"""
import os
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

WINDOWS = os.name == "nt"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def leave_siginfo_flags():
    import ctypes as c

    class Action(c.Structure):
        _fields_ = [("handler", c.c_void_p), ("mask", c.c_uint32), ("flags", c.c_int)]

    SA_SIGINFO = 0x40
    libc = c.CDLL(None)
    handler = c.cast(libc.abort, c.c_void_p).value
    for sig in (signal.SIGHUP, signal.SIGTERM):
        assert libc.sigaction(int(sig), c.byref(Action(handler, 0, SA_SIGINFO)), None) == 0


class Console:
    def __init__(self, command):
        self.out = b""
        (self.start_windows if WINDOWS else self.start_posix)(command)
        threading.Thread(target=self.pump, daemon=True).start()

    def pump(self):
        while True:
            try:
                data = os.read(self.reader, 65536)
            except OSError:
                break
            if not data:
                break
            self.out += data

    def start_posix(self, command):
        import pty

        self.reader, self.keep = pty.openpty()
        self.writer = self.reader
        self.resize(80, 25)
        self.before = self.mode()
        self.news, tell = os.pipe()
        finished, self.finish = os.pipe()
        if os.fork() == 0:
            try:
                os.close(self.finish)
                self.lead_session(command, tell, finished)
            finally:
                os._exit(127)
        os.close(tell)
        os.close(finished)
        self.pid = int(self.next_news(20))

    def lead_session(self, command, tell, finished):
        os.login_tty(self.keep)
        os.environ["TERM"] = "xterm-256color"
        pid = os.fork()
        if pid == 0:
            if sys.platform == "darwin":
                leave_siginfo_flags()
            os.execv(command[0], command)
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        os.write(tell, b"%d\n" % pid)
        os.write(tell, b"%d\n" % os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
        os.read(finished, 1)

    def next_news(self, seconds):
        line = b""
        while not line.endswith(b"\n"):
            if not select.select([self.news], [], [], seconds)[0]:
                return None
            part = os.read(self.news, 1)
            assert part, "tiến trình giữ phiên đã chết"
            line += part
        return line

    def start_windows(self, command):
        import ctypes as c
        import ctypes.wintypes as w
        import msvcrt

        class Startup(c.Structure):
            _fields_ = [("cb", w.DWORD), ("names", c.c_void_p * 3), ("numbers", w.DWORD * 8), ("words", w.WORD * 2), ("reserved", c.c_void_p), ("handles", c.c_void_p * 3), ("attributes", c.c_void_p)]

        class Process(c.Structure):
            _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]

        self.c = c
        self.k = k = c.WinDLL("kernel32", use_last_error=True)
        k.CreatePseudoConsole.argtypes = [c.c_uint32, w.HANDLE, w.HANDLE, w.DWORD, c.POINTER(c.c_void_p)]
        k.ResizePseudoConsole.argtypes = [c.c_void_p, c.c_uint32]
        k.UpdateProcThreadAttribute.argtypes = [c.c_void_p, w.DWORD, c.c_size_t, c.c_void_p, c.c_size_t, c.c_void_p, c.c_void_p]
        k.WaitForSingleObject.argtypes = [w.HANDLE, w.DWORD]
        k.GetExitCodeProcess.argtypes = [w.HANDLE, c.POINTER(w.DWORD)]
        k.TerminateProcess.argtypes = [w.HANDLE, w.UINT]
        in_read, in_write, out_read, out_write = (w.HANDLE() for _ in range(4))
        assert k.CreatePipe(c.byref(in_read), c.byref(in_write), None, 0)
        assert k.CreatePipe(c.byref(out_read), c.byref(out_write), None, 0)
        self.console = c.c_void_p()
        assert k.CreatePseudoConsole(80 | 25 << 16, in_read, out_write, 0, c.byref(self.console)) == 0
        k.CloseHandle(in_read)
        k.CloseHandle(out_write)
        size = c.c_size_t()
        k.InitializeProcThreadAttributeList(None, 1, 0, c.byref(size))
        self.attributes = c.create_string_buffer(size.value)
        assert k.InitializeProcThreadAttributeList(self.attributes, 1, 0, c.byref(size))
        assert k.UpdateProcThreadAttribute(self.attributes, 0, 0x20016, self.console, c.sizeof(c.c_void_p), None, None)
        start = Startup()
        start.cb = c.sizeof(Startup)
        start.numbers[7] = 0x100
        start.attributes = c.cast(self.attributes, c.c_void_p)
        made = Process()
        k.SetConsoleCtrlHandler(None, False)
        line = c.create_unicode_buffer(subprocess.list2cmdline(command))
        assert k.CreateProcessW(None, line, None, None, False, 0x80000, None, None, c.byref(start), c.byref(made)), c.get_last_error()
        self.process = w.HANDLE(made.process)
        self.writer = msvcrt.open_osfhandle(in_write.value, 0)
        self.reader = msvcrt.open_osfhandle(out_read.value, 0)

    def send(self, data):
        os.write(self.writer, data)

    def resize(self, columns, rows):
        if WINDOWS:
            self.k.ResizePseudoConsole(self.console, columns | rows << 16)
        else:
            import fcntl
            import struct
            import termios

            fcntl.ioctl(self.reader, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))

    def until(self, text, seconds=20):
        want = text.encode()
        end = time.time() + seconds
        while time.time() < end:
            if want in self.plain():
                return
            time.sleep(0.01)
        raise AssertionError(f"không thấy {text!r}")

    def plain(self):
        return re.sub(rb"\x1b(\[[0-9;?]*[A-Za-z]|\][^\x07]*\x07)", b"", self.out)

    def code(self, seconds=20):
        if WINDOWS:
            if self.k.WaitForSingleObject(self.process, int(seconds * 1000)) != 0:
                self.k.TerminateProcess(self.process, 1)
                raise AssertionError("chương trình không kết thúc")
            got = self.c.c_uint32()
            self.k.GetExitCodeProcess(self.process, self.c.byref(got))
            time.sleep(0.2)
            return got.value
        got = self.next_news(seconds)
        if got is None:
            os.kill(self.pid, signal.SIGKILL)
            raise AssertionError("chương trình không kết thúc")
        time.sleep(0.1)
        return int(got)

    def mode(self):
        import termios

        found = termios.tcgetattr(self.keep)
        found[3] &= ~termios.PENDIN
        return found

    def restored(self):
        assert self.out.rfind(b"\x1b[?2004l") > self.out.rfind(b"\x1b[?2004h"), "chưa tắt chế độ dán"
        if not WINDOWS:
            assert self.mode() == self.before, "chưa trả lại chế độ terminal"


def editing(t):
    t.until("Some((80, 25)) true true true")
    t.until("SECOND true")
    t.send("chào".encode())
    t.until("> chào")
    t.send(b"\x1b[D")
    t.send(b"!\r")
    t.until('LINE ["chà!o"]')
    t.send(b"\x1b[A")
    t.send(b"?\r")
    t.until('LINE ["chà!o?"]')
    t.send(b"\x1b")
    t.until("ESC true")
    t.resize(60, 20)
    t.until("RESIZE 60 20")
    t.send(b"\x03")
    t.until("CTRL C")
    if not WINDOWS:
        t.send("\x1b[200~một\nhai\x1b[201~".encode())
        t.until("hai")
        t.send(b"\r")
        t.until('LINE ["một\\nhai"]')
    t.send(b"close\r")
    t.until("NEXT true")
    t.until("CLOSED")
    t.until("AGAIN")
    t.restored()
    t.until("INTERRUPT READY")
    t.send(b"\x03")
    t.until("INTERRUPT 0")
    t.send(b"\x03")
    t.until("INTERRUPT 1")
    assert t.code() == 0


def leaving(word, want):
    def run(t):
        t.until("READY")
        t.send(word.encode() + b"\r")
        got = t.code()
        assert got == want, f"mã thoát {got}, cần {want}"
        t.restored()

    return run


def killed(sig):
    def run(t):
        t.until("> ")
        os.kill(t.pid, sig)
        got = t.code()
        assert got == -sig, f"mã thoát {got}, cần {-sig}"
        t.restored()

    return run


def main():
    dg, js = sys.argv[1], "js" in sys.argv[2:]
    cases = [("editing", editing), ("panic", leaving("panic", 101)), ("exit", leaving("exit", 5))]
    if not js:
        cases.append(("deep", leaving("deep", 101)))
    if not WINDOWS:
        cases += [("sigterm", killed(signal.SIGTERM)), ("sighup", killed(signal.SIGHUP))]
    failed = 0
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        built = os.path.join(folder, "console.js" if js else "console.exe")
        subprocess.run([dg, "build", *(["--target", "js"] if js else []), os.path.join(ROOT, "tests/term/console.dg"), "-o", built], check=True, stdout=subprocess.DEVNULL)
        command = [shutil.which("node"), built] if js else [built]
        for name, run in cases:
            t = Console(command)
            try:
                run(t)
                print("PASS", "js" if js else "native", name)
            except AssertionError as e:
                failed += 1
                print("FAIL", "js" if js else "native", name, e)
                print(t.out.decode("utf-8", "replace").replace("\x1b", "^")[-3000:])
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
