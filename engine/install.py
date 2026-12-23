#!/usr/bin/env python3
"""Builds and installs one half of Wine, from the install rules of its Makefile.

    install.py windows|mac DESTINATION JOBS     (in the build folder)

Wine installs both halves with one target. This picks the files of one.
"""

import os
import re
import subprocess
import sys

half, destination, jobs = sys.argv[1:]
makefile = open("Makefile").read().replace("\\\n", " ")
variables = {
    "DESTDIR": "",
    "bindir": destination + "/bin",
    "libdir": destination + "/lib",
    "datadir": destination + "/share",
    "INSTALL_DATA_FLAGS": "",
    "INSTALL_PROGRAM_FLAGS": "",
}
wanted = {
    "windows": lambda d: d.endswith("-windows") or "/share/wine" in d,
    "mac": lambda d: d.endswith("-unix") or d.endswith("/bin"),
}[half]

copies = []  # (strip command or None, folder, files)
rule = False
for line in makefile.splitlines():
    if line and line[0] not in "\t #":
        rule = re.match(r"install install-lib(?: install-unixlib)?::", line) is not None
    if not rule or not line.startswith("\ttools/install "):
        continue
    line = re.sub(r"\$\((\w+)\)", lambda m: variables.get(m[1], m[0]), line)
    into = re.search(r" -t (\S+) (.*)", line)
    if into and wanted(into[1]):
        strip = re.search(r'--strip-program="([^"]*)"', line)
        copies.append((strip and strip[1], into[1], into[2].split()))

files = [f for _, _, names in copies for f in names]
if not files:
    sys.exit("found nothing to install")
print(f"building {len(files)} files", flush=True)
targets = "\n".join(f for f in files if not f.startswith("../"))
with open("targets.mk", "w") as f:
    f.write("include Makefile\nhalf: " + targets.replace("\n", " ") + "\n")
# -k: one run shows everything that does not compile.
subprocess.run(["make", "-f", "targets.mk", "-k", "-j", jobs, "half"], check=True)

for strip, folder, names in copies:
    os.makedirs(folder, exist_ok=True)
    mode = "755" if half == "mac" else "644"
    subprocess.run(["install", "-m", mode, *names, folder], check=True)
    if half == "windows" and strip:
        for name in names:
            path = os.path.join(folder, os.path.basename(name))
            subprocess.run([*strip.split(), path], check=True)
