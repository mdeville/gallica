#!/usr/bin/env python3
"""Records a GIF of the library of the GUI: scripts/demo-gif.py LIBRARY [GIF]

LIBRARY is a folder of downloads, with text saved for the search to find
something. It is only read: the application gets a temporary folder of links to
it, and temporary settings. Gallica is not contacted.

Needs Xvfb and ffmpeg, which the dev shell has. The clicks are at fixed places of the window: adjust
them in `demo` when the layout changes. DEMO_WORD is the word searched, and
DEMO_SCAN_SECONDS how long a first scan is given.
"""

import os
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

WIDTH, HEIGHT = 1100, 720
FPS = 10
KEYS = {"Escape": 9, "Return": 36, "Right": 114, " ": 65}
for first, row in ((24, "qwertyuiop"), (38, "asdfghjkl"), (52, "zxcvbnm")):
    KEYS.update({key: first + i for i, key in enumerate(row)})


class Display:
    """Mouse, keyboard and picture of an X display."""

    def __init__(self, display):
        self.x = socket.socket(socket.AF_UNIX)
        self.x.connect(f"/tmp/.X11-unix/X{display}")
        self.x.sendall(struct.pack("<BxHHHHxx", 0x6C, 11, 0, 0, 0))
        status, length = struct.unpack("<B5xH", self.read(8))
        setup = self.read(length * 4)
        assert status == 1, "the display refuses the connection"
        vendor, formats = struct.unpack_from("<H", setup, 16)[0], setup[21]
        self.root = struct.unpack_from("<I", setup, 32 + (vendor + 3) // 4 * 4 + formats * 8)[0]
        self.x.sendall(struct.pack("<BxHHxx", 98, 4, 5) + b"XTEST\0\0\0")
        self.xtest = self.reply()[9]
        self.at = (WIDTH // 2, HEIGHT // 2)

    def read(self, size):
        data = b""
        while len(data) < size:
            data += self.x.recv(size - len(data)) or sys.exit("the display is gone")
        return data

    def reply(self):
        """The next reply. Notices, as of a change of keyboard, are skipped."""
        while (packet := self.read(32))[0] != 1:
            if packet[0] == 0:
                sys.exit(f"the display answers with error {packet[1]}")
        return packet

    def focus(self):
        """Gives the keyboard to the window: there is no window manager."""
        self.x.sendall(struct.pack("<BxHI", 15, 2, self.root))
        reply = self.reply()
        windows = self.read(struct.unpack_from("<I", reply, 4)[0] * 4)
        self.x.sendall(struct.pack("<BBH4sI", 42, 1, 3, windows[-4:], 0))

    def fake(self, kind, detail=0, x=0, y=0):
        event = struct.pack("<BBxxII8xhh8x", kind, detail, 0, 0, x, y)
        self.x.sendall(struct.pack("<BBH", self.xtest, 2, 9) + event)

    def picture(self, pointer):
        """The pixels, on which an arrow is drawn: they come without it."""
        area = (0, 0, WIDTH, HEIGHT, 0xFFFFFFFF)
        self.x.sendall(struct.pack("<BBHIhhHHI", 73, 2, 5, self.root, *area))
        size = struct.unpack_from("<I", self.reply(), 4)[0] * 4
        pixels = bytearray(self.read(size))
        for row in range(16):
            y, width = pointer[1] + row, min(row + 1, 18 - row) if row > 11 else row + 1
            for x in range(pointer[0], min(pointer[0] + width, WIDTH)):
                edge = x in (pointer[0], pointer[0] + width - 1) or row == 15
                if y < HEIGHT:
                    at = (y * WIDTH + x) * 4
                    pixels[at : at + 3] = b"\0\0\0" if edge else b"\xff\xff\xff"
        return pixels

    def move(self, x, y):
        (x0, y0), steps = self.at, 20
        for i in range(1, steps + 1):
            self.at = (x0 + (x - x0) * i // steps, y0 + (y - y0) * i // steps)
            self.fake(6, 0, *self.at)
            time.sleep(0.02)

    def click(self, x, y, wait=1.0):
        self.move(x, y)
        self.press(1, 4)
        time.sleep(wait)

    def press(self, detail, kind=2):
        self.fake(kind, detail)
        time.sleep(0.04)
        self.fake(kind + 1, detail)
        time.sleep(0.06)

    def type(self, text, wait=1.0):
        for key in text:
            self.press(KEYS[key])
        self.press(KEYS["Return"])
        time.sleep(wait)


def record(display, ui, video, over):
    """Writes what the display shows until `over`."""
    screen = Display(display)
    encode = ["ffmpeg", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "bgr0"]
    encode += ["-video_size", f"{WIDTH}x{HEIGHT}", "-framerate", str(FPS), "-i", "-"]
    encode += ["-c:v", "ffv1", video]
    with subprocess.Popen(encode, stdin=subprocess.PIPE) as ffmpeg:
        start, frame = time.monotonic(), 0
        while not over.is_set():
            ffmpeg.stdin.write(screen.picture(ui.at))
            frame += 1
            time.sleep(max(0, start + frame / FPS - time.monotonic()))


def demo(ui):
    ui.click(150, 125)  # the first periodical
    ui.click(600, 143, 2)  # its second issue
    ui.click(370, 470, 2)  # a page
    for _ in range(2):
        ui.press(KEYS["Right"])
        time.sleep(1)
    ui.move(350, 300)
    for button in (4, 4, 4, 5, 5, 5):  # the wheel, in then out
        ui.press(button, 4)
        time.sleep(0.4)
    ui.click(165, 47)  # Search the pages
    ui.click(300, 95, 0.3)
    ui.type(os.environ.get("DEMO_WORD", "chapeau"), 2.5)
    ui.click(300, 170)  # Select all
    ui.click(500, 170, 0.3)  # a new collection
    ui.type("ma collection")
    ui.click(275, 47)  # Collections
    ui.click(70, 125, 3)


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    library = Path(sys.argv[1]).resolve(strict=True)
    gif = Path(sys.argv[2] if len(sys.argv) == 3 else "demo.gif").resolve()
    repository = Path(__file__).resolve().parent.parent
    build = ["cargo", "build", "--release", "-p", "gallica-gui"]
    subprocess.run(build, cwd=repository, check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", repository / "target"))

    started = []
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        downloads = tmp / "Gallica"
        downloads.mkdir()
        for entry in library.iterdir():
            if entry.is_dir():
                (downloads / entry.name).symlink_to(entry)
        config = tmp / "config.toml"
        config.write_text(f'language = "en"\noutput_dir = "{downloads}"\n')
        try:
            out, into = os.pipe()
            screen = f"{WIDTH}x{HEIGHT}x24"
            xvfb = ["Xvfb", "-displayfd", str(into), "-screen", "0", screen]
            started.append(
                subprocess.Popen(xvfb, pass_fds=[into], stderr=subprocess.DEVNULL)
            )
            os.close(into)
            display = os.read(out, 16).decode().strip() or sys.exit("Xvfb does not start")
            env = {**os.environ, "DISPLAY": f":{display}", "LIBGL_ALWAYS_SOFTWARE": "1"}
            env["XDG_STATE_HOME"] = str(tmp)
            env.pop("WAYLAND_DISPLAY", None)
            gui = [target / "release/gallica-gui", "--config", config]
            started.append(subprocess.Popen(gui, env=env, stderr=subprocess.DEVNULL))
            time.sleep(4)
            ui = Display(display)
            ui.focus()
            ui.click(129, 15)  # Library
            ui.click(WIDTH // 2, 358)  # Scan the folder
            if not (downloads / "library.sqlite").exists():
                sys.exit("the button that scans the folder has moved")
            time.sleep(float(os.environ.get("DEMO_SCAN_SECONDS", "10")))

            video = tmp / "demo.mkv"
            over = threading.Event()
            recorder = threading.Thread(target=record, args=(display, ui, video, over))
            recorder.start()
            try:
                time.sleep(1)
                demo(ui)
            finally:
                over.set()
                recorder.join()
            if started[1].poll() is not None:
                sys.exit("the application stopped during the demo")
        finally:
            for process in reversed(started):
                process.terminate()
                process.wait()
        # Flat colours, and no dots over them: the file is half as large.
        palette = "split[a][b];[a]palettegen=stats_mode=full[p]"
        palette += ";[b][p]paletteuse=dither=none:diff_mode=rectangle"
        encode = ["ffmpeg", "-loglevel", "error", "-y", "-i", video]
        encode += ["-vf", f"fps=8,scale=800:-1:flags=lanczos,{palette}", gif]
        subprocess.run(encode, check=True)
    print(f"{gif}: {gif.stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
