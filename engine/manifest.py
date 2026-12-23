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
steam = {"steamwebhelper.exe": {"CommandLineAppend": "--in-process-gpu"}}


def component(name, kind, licence, path):
    file = f"arak-{name}-{version}.tar.xz"
    data = open(os.path.join(folder, file), "rb").read()
    return {
        "kind": kind,
        "url": f"{RELEASES}/engine-{version}/{file}",
        "sha256": hashlib.sha256(data).hexdigest(),
        "size": len(data),
        "license": licence,
        "extract": {"into": path, "subpath": path},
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
