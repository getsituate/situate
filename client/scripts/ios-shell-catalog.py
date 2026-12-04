#!/usr/bin/env python3
import argparse
import plistlib
import subprocess
from pathlib import Path


FRAMEWORKS = ("ios_system", "files", "shell", "text")


def exported_symbols(binary):
    symbols = subprocess.check_output(
        ["nm", "-arch", "arm64", "-gUj", str(binary)], text=True
    )
    return set(symbols.splitlines())


def bundle_catalog(source, kit):
    libraries = {
        f"{name}.framework/{name}": exported_symbols(kit / f"{name}.framework" / name)
        for name in FRAMEWORKS
    }
    libraries["SELF"] = libraries["ios_system.framework/ios_system"]
    catalog = plistlib.loads(source.read_bytes())
    included = {}
    for name, binding in catalog.items():
        if not isinstance(binding, list) or len(binding) != 4 or not all(isinstance(part, str) for part in binding):
            raise ValueError(f"Invalid command binding: {name}")
        library, entrypoint, *_ = binding
        if f"_{entrypoint}" in libraries.get(library, ()):
            included[name] = binding if library == "SELF" else [f"@rpath/{library}", *binding[1:]]
    if not included:
        raise ValueError("The shell kit has no commands with matching exports")
    (kit / "commandDictionary.plist").write_bytes(plistlib.dumps(included))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Match shell commands to the bundled iOS frameworks.")
    parser.add_argument("source", type=Path)
    parser.add_argument("kit", type=Path)
    args = parser.parse_args()
    bundle_catalog(args.source, args.kit)
