#!/usr/bin/env python3
"""Compile a checkout's shader recipe in isolation and check the release ELF."""

import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib


def toml_value(value):
    if isinstance(value, dict):
        pairs = [f"{json.dumps(k)} = {toml_value(v)}" for k, v in value.items()]
        return "{ " + ", ".join(pairs) + " }"
    return json.dumps(value)


def compile_modules(root, scratch):
    engine = root / "crates/voxel-engine"
    recipe = engine / "build.rs"
    modules = scratch / "modules"
    modules.mkdir()
    driver = scratch / "compile-shaders"
    # Current recipes use only std. Older build.rs versions use anyhow. Build
    # their driver from the checkout's declared build dependencies and lock.
    manifest = tomllib.loads((engine / "Cargo.toml").read_text())
    workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    edition = manifest["package"]["edition"]
    if isinstance(edition, dict):
        edition = workspace["package"]["edition"]
    env = dict(os.environ, CARGO_MANIFEST_DIR=str(engine), OUT_DIR=str(modules))
    deps = manifest.get("build-dependencies", {})
    if deps:
        lines = ['[package]', 'name = "shader-recipe"', 'version = "0.0.0"',
                 f'edition = {toml_value(edition)}', 'build = false', '[[bin]]',
                 'name = "compile-shaders"', f'path = {toml_value(str(recipe))}', '[dependencies]']
        for name, dep in deps.items():
            base = engine
            if isinstance(dep, dict) and dep.get("workspace"):
                base = root
                inherited = workspace["dependencies"][name]
                resolved = dict(inherited) if isinstance(inherited, dict) else {"version": inherited}
                for k, v in dep.items():
                    if k == "features":
                        resolved[k] = resolved.get(k, []) + v
                    elif k != "workspace":
                        resolved[k] = v
                dep = resolved
            if isinstance(dep, dict) and "path" in dep:
                dep = dict(dep, path=str((base / dep["path"]).resolve()))
            lines.append(f"{toml_value(name)} = {toml_value(dep)}")
        (scratch / "Cargo.toml").write_text("\n".join(lines) + "\n")
        shutil.copyfile(root / "Cargo.lock", scratch / "Cargo.lock")
        target = scratch / "target"
        # Running in scratch excludes local Cargo configuration and artifacts.
        build_env = dict(env, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target))
        build_env.pop("CARGO_BUILD_TARGET", None)
        subprocess.run(["cargo", "build", "--offline", "--quiet"], cwd=scratch, env=build_env, check=True)
        driver = target / "debug/compile-shaders"
    else:
        subprocess.run(["rustc", "--edition", edition, recipe, "-o", driver], cwd=scratch, env=env, check=True)
    subprocess.run([driver], cwd=engine, env=env, stdout=subprocess.DEVNULL, check=True)
    return modules


def load_segments(elf):
    # Only bytes mapped into the running program count. Debug sections and
    # data appended to an executable must never satisfy a missing module.
    if elf[:4] != b"\x7fELF" or elf[4:5] not in (b"\x01", b"\x02") or elf[5:6] not in (b"\x01", b"\x02"):
        raise ValueError("expected a 32-bit or 64-bit ELF executable")
    endian = "<" if elf[5] == 1 else ">"
    wide = elf[4] == 2
    layout = "16sHHIQQQIHHHHHH" if wide else "16sHHIIIIIHHHHHH"
    header = struct.unpack_from(endian + layout, elf)
    if header[1] not in (2, 3):  # ET_EXEC, ET_DYN (including PIE)
        raise ValueError("expected an ELF executable or shared object")
    start, size, count = header[5], header[9], header[10]
    fmt = struct.Struct(endian + ("IIQQQQQQ" if wide else "IIIIIIII"))
    if size < fmt.size or start + count * size > len(elf):
        raise ValueError("invalid ELF program headers")
    segments = []
    for i in range(count):
        entry = fmt.unpack_from(elf, start + i * size)
        if entry[0] == 1:  # PT_LOAD
            pos, length = (entry[2], entry[5]) if wide else (entry[1], entry[4])
            if pos + length > len(elf):
                raise ValueError("truncated ELF load segment")
            segments.append((pos, pos + length))
    if not segments:
        raise ValueError("ELF has no loadable segments")
    return segments


def verify(checkout, executable):
    engine = checkout / "crates/voxel-engine"
    with executable.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as elf:
        segments = load_segments(elf)
        with tempfile.TemporaryDirectory(prefix="longvoxel-shaders-") as d:
            out = compile_modules(checkout, Path(d))
            outputs = sorted(out.glob("*.spv"))
            if not outputs:
                raise ValueError("the build script emitted no shaders")
            # A stale OUT_DIR could also conceal a recipe that forgot a variant
            # still referenced by Rust. Such an executable is equally invalid.
            declared = set()
            for source in (engine / "src").rglob("*.rs"):
                declared.update(re.findall(r'"/([^/"\s]+\.spv)"', source.read_text()))
            missing = declared.difference(p.name for p in outputs)
            if missing:
                raise ValueError("build.rs did not generate " + ", ".join(sorted(missing)))
            matches = 0
            for module in outputs:
                data = module.read_bytes()
                if data[:4] != b"\x03\x02\x23\x07" or len(data) < 20:
                    raise ValueError(f"invalid SPIR-V in {module.name}")
                if any(elf.find(data, lo, hi) >= 0 for lo, hi in segments):
                    matches += 1
                else:
                    print(f"Missing {module.name}  sha256 {hashlib.sha256(data).hexdigest()}", file=sys.stderr)
    print(f"Matched {matches}/{len(outputs)} shader modules from {checkout} in {executable}", flush=True)
    return matches == len(outputs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--checkout", type=Path, default=Path.cwd(),
                        help="source checkout root (default: current directory)")
    args = parser.parse_args()
    try:
        return 0 if verify(args.checkout.resolve(), args.executable.resolve()) else 1
    except (OSError, ValueError, KeyError, struct.error, subprocess.CalledProcessError) as e:
        print(f"Shader verification failed: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
