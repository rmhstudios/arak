#!/usr/bin/env python3
"""Writes the manifest the app installs an engine from.

    manifest.py VERSION FOLDER-WITH-THE-ARCHIVES
"""

import hashlib
import json
import os
import sys

version, folder = sys.argv[1:]
RELEASES = "https://github.com/rmhstudios/arak/releases/download"
# What D3DMetal's archive has from Apple; the rest of it is another Wine.
D3DMETAL = "atidxx64 d3d10 d3d11 d3d12 dxgi nvapi64 nvngx nvngx-on-metalfx".split()
steam = {"steamwebhelper.exe": {"CommandLineAppend": "--in-process-gpu"}}


def component(name, kind, licence, path, subpath=None):
    file = f"arak-{name}-{version}.tar.xz"
    data = open(os.path.join(folder, file), "rb").read()
    return {
        "kind": kind,
        "url": f"{RELEASES}/engine-{version}/{file}",
        "sha256": hashlib.sha256(data).hexdigest(),
        "size": len(data),
        "license": licence,
        "extract": {"into": path, "subpath": subpath or path},
    }


json.dump(
    {
        "id": f"x64-arak-{version}",
        "displayName": f"Arak {version} (Wine 11.0)",
        "arch": "x86_64",
        "minMacOS": "14.0",
        "requires": ["rosetta2"],
        "direct3D9": "wined3d",
        "baseEnv": {
            "DYLD_FALLBACK_LIBRARY_PATH": "${frameworks}",
            "GST_PLUGIN_SYSTEM_PATH_1_0": "${frameworks}/gstreamer-1.0",
            "WINEDEBUG": "fixme-all",
        },
        "rendererAppDefaults": {"d3dmetal": steam, "dxmt": steam},
        "components": {
            "wine": component("engine", "engine", "LGPL-2.1-or-later", "engine"),
            "frameworks": component(
                "frameworks", "frameworks", "LGPL-2.1-or-later and others", "frameworks"
            ),
            "renderers": component(
                "renderers", "renderer", "LGPL-2.1-or-later, Zlib", "renderers"
            ),
            "bridge": component(
                "bridge", "bridge", "Steamworks SDK, LGPL-2.1-or-later", "engine", "bridge"
            ),
            # Apple lets nobody pass it on for money, and we do not pass it on at
            # all: the app gets it from there once its user accepts the licence.
            "d3dmetal": {
                "kind": "renderer",
                "url": "https://github.com/Gcenx/game-porting-toolkit/releases/download/Game-Porting-Toolkit-3.0-3/game-porting-toolkit-3.0-3.tar.xz",
                "sha256": "d377683937340f914823dbb2e1252b329cbf834ff58907d0293db8cebf0e392e",
                "size": 239200808,
                "license": "Apple Game Porting Toolkit",
                "needsLicence": "apple-gptk-license-2023-08-17",
                "version": "3.0",
                "extract": {
                    "into": "renderers/d3dmetal",
                    "subpath": "Game Porting Toolkit.app/Contents/Resources/wine/lib",
                    "only": ["external"]
                    + [f"wine/x86_64-windows/{name}.dll" for name in D3DMETAL]
                    + [f"wine/x86_64-unix/{name}.so" for name in D3DMETAL],
                },
            },
            "winetricks": {
                "kind": "tool",
                "url": "https://raw.githubusercontent.com/Winetricks/winetricks/5a59ea07513b24093bd90fad943ecf9543cf05bc/src/winetricks",
                "sha256": "f35c29737ca08a583569e6a3752d52fbe23333c5acfad5f16c4177d25eaf3f4b",
                "license": "LGPL-2.1-or-later",
            },
        },
    },
    sys.stdout,
    indent=2,
)
print()
