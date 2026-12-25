"""Client for the native engine process built from replay/."""
import os
from pathlib import Path
import subprocess

DEFAULT = Path(__file__).parent / "replay/target/release/allinputs-replay"


def show(data):
    return data.hex() if data else "-"


class Engine:
    def __init__(self, binary=None):
        binary = binary or os.environ.get("ALLINPUTS_REPLAY", DEFAULT)
        self.process = subprocess.Popen([str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        self.process.stdout.close()
        self.process.wait()

    def ask(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()
        reply = self.process.stdout.readline().strip()
        if not reply:
            raise RuntimeError(f"engine process ended on: {line[:200]}")
        return reply

    def run(self, code, call):
        """(ok, output, final storage, logs) of one real execution."""
        slots = ",".join(f"{k:x}={v:x}" for k, v in call["storage"].items() if v) or "-"
        ok, output, storage, logs = self.ask(
            f"E {show(code)} {show(call['data'])} {call['caller']:x} {call['value']:x} "
            f"{call['time']} {call['number']} {slots}").split()
        final = {} if storage == "-" else {int(k, 16): int(v, 16) for k, v in (p.split("=") for p in storage.split(","))}
        return ok == "1", b"" if output == "-" else bytes.fromhex(output), final, logs

    def keccak(self, data):
        return self.ask(f"H {show(data)}")

    def fuzz(self, a, b, cases, seed=1):
        found, count, seconds = self.ask(f"F {show(a)} {show(b)} {cases} {seed}").split()
        return found == "DIFF", int(count), float(seconds)
