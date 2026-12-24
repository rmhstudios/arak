#!/usr/bin/env python3
"""Takes what games' videos need out of GStreamer's official macOS packages.

    gstreamer.py RUNTIME.pkg DEVEL.pkg LIBRARIES HEADERS

Keeps the plugins below and the libraries they load, 64-bit Intel only. None of
the packages GStreamer marks as GPL are opened. Runs anywhere bsdtar does.
"""

import lzma
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
import xml.etree.ElementTree as ET

PACKAGES = [
    "base-system-1.0",
    "gstreamer-1.0-core",
    "gstreamer-1.0-playback",
    "gstreamer-1.0-codecs",
    "gstreamer-1.0-codecs-restricted",
    "gstreamer-1.0-effects",
    "gstreamer-1.0-libav",
]
HEADER_PACKAGES = ["base-system-1.0-devel", "gstreamer-1.0-core-devel"]
PLUGINS = """
    app asf audioconvert audioparsers audiorate audioresample avi coreelements
    dav1d deinterlace flac id3demux isomp4 libav matroska mpegpsdemux
    mpegtsdemux mpg123 ogg opus opusparse playback rawparse theora
    typefindfunctions videoconvertscale videofilter videoparsersbad videorate
    volume vorbis vpx wavparse
""".split()
INTEL = 0x01000007


def payloads(package, wanted, into):
    """Unpacks the named packages inside `package`, a xar archive."""
    with open(package, "rb") as f:
        _, header, _, packed, _, _ = struct.unpack(">IHHQQI", f.read(28))
        f.seek(header)
        contents = ET.fromstring(zlib.decompress(f.read(packed)))
        found = {}
        for part in contents.iter("file"):
            for inner in part.findall("file"):
                if inner.findtext("name") == "Payload":
                    data = inner.find("data")
                    where = header + packed + int(data.findtext("offset"))
                    found[part.findtext("name")] = where, int(data.findtext("length"))
        for name in wanted:
            at, length = next(v for k, v in found.items() if k.rsplit("-", 2)[0] == name)
            f.seek(at)
            if f.read(4) != b"pbzx":
                sys.exit(f"{name}: not packed the way this script knows")
            f.read(8)
            tar = subprocess.Popen(["bsdtar", "-xf", "-", "-C", into], stdin=subprocess.PIPE)
            while f.tell() < at + length:
                _, size = struct.unpack(">QQ", f.read(16))
                block = f.read(size)
                tar.stdin.write(lzma.decompress(block) if block[:4] == b"\xfd7zX" else block)
            tar.stdin.close()
            if tar.wait():
                sys.exit(f"{name}: could not unpack")


def intel_half(path):
    data = open(path, "rb").read()
    magic, count = struct.unpack(">II", data[:8])
    if magic != 0xCAFEBABE:
        return data
    for i in range(count):
        cpu, _, offset, size, _ = struct.unpack(">IIIII", data[8 + 20 * i : 28 + 20 * i])
        if cpu == INTEL:
            return data[offset : offset + size]
    sys.exit(f"{path}: no Intel half")


def loads(macho):
    """The libraries a Mach-O file loads."""
    count = struct.unpack("<I", macho[16:20])[0]
    at = 32
    for _ in range(count):
        command, size = struct.unpack("<II", macho[at : at + 8])
        # LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB
        if command in (0xC, 0x80000018, 0x8000001F):
            name = at + struct.unpack("<I", macho[at + 8 : at + 12])[0]
            yield macho[name : macho.index(b"\0", name)].decode()
        at += size


def main():
    runtime, devel, libraries, headers = sys.argv[1:]
    with tempfile.TemporaryDirectory(dir=os.path.dirname(os.path.abspath(runtime))) as tmp:
        payloads(runtime, PACKAGES, tmp)
        lib = os.path.join(tmp, "lib")
        os.makedirs(os.path.join(libraries, "gstreamer-1.0"))
        todo = [f"gstreamer-1.0/libgst{p}.dylib" for p in PLUGINS]
        # What Wine's own module loads.
        todo += [f"libgst{n}-1.0.0.dylib" for n in ("reamer", "audio", "tag", "video")]
        done = set()
        while todo:
            name = todo.pop()
            if name in done:
                continue
            done.add(name)
            macho = intel_half(os.path.join(lib, name))
            with open(os.path.join(libraries, name), "wb") as out:
                out.write(macho)
            for needed in loads(macho):
                if needed.startswith("@"):
                    todo.append(needed.rsplit("/", 1)[1])
                elif not needed.startswith(("/usr/lib/", "/System/")):
                    sys.exit(f"{name} loads {needed}")
        total = sum(os.path.getsize(os.path.join(libraries, n)) for n in done)
        print(f"{len(done)} GStreamer libraries, {total >> 20} MB")

    with tempfile.TemporaryDirectory(dir=os.path.dirname(os.path.abspath(devel))) as tmp:
        payloads(devel, HEADER_PACKAGES, tmp)
        for name in ("gstreamer-1.0", "glib-2.0"):
            shutil.copytree(os.path.join(tmp, "include", name), os.path.join(headers, name))
        shutil.copy(os.path.join(tmp, "lib/glib-2.0/include/x86_64/glibconfig.h"), headers)


main()
