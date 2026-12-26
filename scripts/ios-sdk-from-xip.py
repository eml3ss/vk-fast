#!/usr/bin/env python3
"""Takes the iPhoneOS SDK out of an Xcode .xip on Linux, for
scripts/ios-ipa-linux.sh (docs/ios.md), without unpacking the rest of Xcode:

    python3 scripts/ios-sdk-from-xip.py Xcode_26.5_Apple_silicon.xip [destination]

The destination defaults to ~/.local/share/ios-sdk/iPhoneOS<version>.sdk.
A .xip is a xar archive whose "Content" is a pbzx stream (chunks of xz) of a
cpio archive. Files shared between Xcode's SDKs are hard links there, and only
the first link carries the bytes; the others hold a "NULLcanary"
placeholder, so a plain cpio leaves the iPhoneOS SDK full of them. Here each
link gets the bytes of its inode, wherever in the archive they are.
"""
import json, lzma, os, re, struct, sys, zlib

SDK = b"iPhoneOS.platform/Developer/SDKs/iPhoneOS.sdk/"


def content(path):
    """The xar member "Content", as a stream of byte chunks."""
    with open(path, "rb") as f:
        magic, size, _version, toc_len, _toc_raw, _alg = struct.unpack(">4sHHQQI", f.read(28))
        if magic != b"xar!":
            sys.exit("not a .xip (xar) archive")
        f.seek(size)
        toc = zlib.decompress(f.read(toc_len)).decode()
        for entry in re.findall(r"<file .*?</file>", toc, re.S):
            if "<name>Content</name>" in entry:
                offset = int(re.search(r"<offset>(\d+)</offset>", entry).group(1))
                length = int(re.search(r"<length>(\d+)</length>", entry).group(1))
                if "octet-stream" not in entry:
                    sys.exit("unexpected encoding of Content")
                f.seek(size + toc_len + offset)
                while length:
                    chunk = f.read(min(length, 1 << 20))
                    if not chunk:
                        sys.exit("archive cut short")
                    length -= len(chunk)
                    yield chunk
                return
        sys.exit("no Content in the archive")


class Reader:
    """Reads exact byte counts from a chunk stream."""

    def __init__(self, chunks):
        self.chunks = chunks
        self.buffer = bytearray()

    def read(self, n):
        while len(self.buffer) < n:
            chunk = next(self.chunks, None)
            if chunk is None:
                break
            self.buffer += chunk
        out = bytes(self.buffer[:n])
        del self.buffer[:n]
        return out


def pbzx(raw):
    """Decodes a pbzx stream into the cpio bytes it holds."""
    if raw.read(4) != b"pbzx":
        sys.exit("Content is not a pbzx stream")
    flags = struct.unpack(">Q", raw.read(8))[0]
    while flags & (1 << 24):
        head = raw.read(16)
        if len(head) < 16:
            return
        flags, length = struct.unpack(">QQ", head)
        chunk = raw.read(length)
        yield lzma.decompress(chunk) if chunk[:6] == b"\xfd7zXZ\x00" else chunk


def write(path, data, mode, mtime):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if os.path.lexists(path):
        os.chmod(path, 0o644)
        os.remove(path)
    with open(path, "wb") as f:
        f.write(data)
    os.chmod(path, mode & 0o777)
    os.utime(path, (mtime, mtime))


def extract(cpio, dest):
    linked = {}   # (dev, ino) -> bytes of a hard-linked SDK file
    waiting = {}  # (dev, ino) -> [(path, mode, mtime)] still holding a placeholder
    while True:
        magic = cpio.read(6)
        if magic != b"070707":
            if magic:
                sys.exit(f"unexpected cpio header {magic!r}")
            break
        h = cpio.read(70)
        key = (h[0:6], h[6:12])
        mode, nlink, mtime = int(h[12:18], 8), int(h[30:36], 8), int(h[42:53], 8)
        name = cpio.read(int(h[53:59], 8))[:-1]
        if name == b"TRAILER!!!":
            break
        data = cpio.read(int(h[59:70], 8))
        kind = mode & 0o170000
        placeholder = data.startswith(b"NULLcanary")
        if kind == 0o100000 and nlink > 1 and b".sdk/" in name and not placeholder:
            linked[key] = data
            for path, m, t in waiting.pop(key, []):
                write(path, data, m, t)
        at = name.find(SDK)
        if at < 0:
            continue
        path = os.path.join(dest, name[at + len(SDK):].decode())
        if kind == 0o040000:
            os.makedirs(path, exist_ok=True)
        elif kind == 0o120000:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            if os.path.lexists(path):
                os.remove(path)
            os.symlink(data.decode(), path)
        elif kind == 0o100000:
            if placeholder and key in linked:
                data = linked[key]
            elif placeholder:
                waiting.setdefault(key, []).append((path, mode, mtime))
            write(path, data, mode, mtime)
    if waiting:
        sys.exit(f"{sum(map(len, waiting.values()))} files kept their placeholder")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    base = os.path.join(
        os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "ios-sdk"
    )
    work = sys.argv[2] if len(sys.argv) > 2 else os.path.join(base, "iPhoneOS.sdk.partial")
    if os.path.exists(work):
        sys.exit(f"{work} exists")
    extract(Reader(pbzx(Reader(content(sys.argv[1])))), work)
    if len(sys.argv) > 2:
        print(work)
        return
    with open(os.path.join(work, "SDKSettings.json")) as f:
        version = json.load(f)["Version"]
    dest = os.path.join(base, f"iPhoneOS{version}.sdk")
    if os.path.exists(dest):
        sys.exit(f"{dest} exists; the new one is in {work}")
    os.rename(work, dest)
    print(dest)


main()
