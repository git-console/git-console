"""How long a gic that was offline shows old rows after the network is back.

usage: outage.py <work dir> <out csv> <minutes offline> <name=gic binary[:r]> ...

<work dir> is one of report 74's setup.sh, its cache filled by one run.
Every run gets a copy of it, a tunnel (proxy.py) and a tmux server of its
own, and all go offline and come back together. `:r` presses `r` 5 s after
the network is back and then every 10 s, as a user would.

A run counts only when its list said the sync failed before the network came
back, and rows are fresh only when that line is gone and the list still shows
its rows. Line 1 of the screen is never read. Only times are stored.
"""
import csv, os, re, shutil, signal, subprocess, sys, time
sys.dont_write_bytecode = True
from pathlib import Path

HERE = Path(__file__).parent
LIMIT = 1200                               # s to wait for fresh rows


class Run:
    def __init__(self, work, name, gic, press, port):
        self.name, self.press, self.sock = name, press, f"outage-{os.getpid()}-{port}"
        self.dir = work / f"run-{port}"
        shutil.rmtree(self.dir, ignore_errors=True)
        shutil.copytree(work / "gic", self.dir / "gic")
        (self.dir / "cwd").mkdir()
        self.mode("pass")
        self.proxy = subprocess.Popen([sys.executable, HERE / "proxy.py", str(port), self.dir / "mode", self.dir / "proxy.log"])
        text = (work / "run-gic").read_text()
        text = text.replace(str(work / "gic-bin"), "@BIN@").replace(str(work), str(self.dir))
        text = re.sub(r"127\.0\.0\.1:\d+", f"127.0.0.1:{port}", text).replace("@BIN@", str(gic))
        (self.dir / "run-gic").write_text(text)
        (self.dir / "run-gic").chmod(0o700)
        self.conf = work / "tmux.conf"
        self.tmux("new-session", "-d", "-s", "g", "-x", "160", "-y", "45", str(self.dir / "run-gic"))
        self.offline_said = self.fresh = None
        self.pressed = 0

    def tmux(self, *args):
        return subprocess.run(["tmux", "-L", self.sock, "-f", self.conf, *args], capture_output=True, text=True).stdout

    def mode(self, word):
        (self.dir / "mode").write_text(word)

    def screen(self):
        return self.tmux("capture-pane", "-p", "-t", "g").splitlines()[1:]

    def state(self):
        """`rows`, `failed` with the words, or `none`."""
        s = self.screen()
        failed = next((l for l in s[:4] if "sync failed" in l), None)
        if failed:
            return "failed", " ".join(failed.split())
        return ("rows" if sum("[merged]" in l for l in s) > 10 else "none"), ""

    def end(self):
        pid = self.tmux("display-message", "-p", "-t", "g", "#{pane_pid}").strip()
        if pid:
            os.kill(int(pid), signal.SIGTERM)
            time.sleep(0.5)
        self.tmux("kill-server")
        self.proxy.terminate()


def main():
    work, out, minutes = Path(sys.argv[1]).resolve(), sys.argv[2], float(sys.argv[3])
    runs = []
    for i, spec in enumerate(sys.argv[4:]):
        name, gic = spec.split("=")
        runs.append(Run(work, name, gic.removesuffix(":r"), gic.endswith(":r"), 18100 + i))
    try:
        time.sleep(45)
        for r in runs:
            if r.state()[0] != "rows":
                raise SystemExit(f"{r.name}: no rows at the start")
            r.mode("cut")
        print("offline", flush=True)
        time.sleep(minutes * 60)
        for r in runs:
            r.offline_said = r.state()
            print(r.name, r.offline_said, flush=True)
            r.mode("pass")
        back = time.monotonic()
        while time.monotonic() - back < LIMIT and any(r.fresh is None for r in runs):
            gone = time.monotonic() - back
            for r in runs:
                if r.fresh is None and r.state()[0] == "rows":
                    r.fresh = round(gone, 1)
                    print(r.name, "fresh after", r.fresh, flush=True)
                elif r.fresh is None and r.press and gone > 5 + 10 * r.pressed:
                    r.tmux("send-keys", "-t", "g", "r")
                    r.pressed += 1
            time.sleep(0.5)
    finally:
        for r in runs:
            r.end()
    with open(out, "a", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        for r in runs:
            said = r.offline_said and r.offline_said[0] == "failed"
            w.writerow([r.name, minutes, int(r.press), r.pressed, r.fresh if said else "", "" if said else "void"])


if __name__ == "__main__":
    main()
