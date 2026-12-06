"""Line-delimited native simulator requests with bounded shutdown."""

from contextlib import suppress
import json
import queue
import subprocess
import threading


class SimulatorWorker:
    def __init__(self, command, name, *, env=None):
        self.name = name
        self.proc = subprocess.Popen(
            command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8", bufsize=1,
        )
        self.replies = queue.Queue()
        self.reader = threading.Thread(target=self.read_replies, daemon=True)
        self.reader.start()

    def read_replies(self):
        try:
            for line in self.proc.stdout:
                self.replies.put(line)
        finally:
            self.replies.put(None)

    def call(self, request):
        self.proc.stdin.write(request + "\n")
        self.proc.stdin.flush()
        try:
            reply = self.replies.get(timeout=45)
        except queue.Empty as error:
            raise RuntimeError(f"{self.name} stalled during {request.split()[0]}") from error
        if reply is None:
            raise RuntimeError(f"{self.name} exited before replying")
        result = json.loads(reply)
        if "error" in result:
            raise RuntimeError(result["error"])
        return result

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.proc.stdin.write("QUIT\n")
            self.proc.stdin.flush()
        except OSError:
            pass
        finally:
            with suppress(OSError):
                self.proc.stdin.close()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
            self.reader.join(timeout=3)
            self.proc.stdout.close()
