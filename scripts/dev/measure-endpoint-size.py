"""Measure the linked per-endpoint cost on an installed-Auth-capable fixture."""
import argparse
import json
from io import BytesIO
from pathlib import Path
import subprocess


def uleb(stream):
    value = 0
    for shift in range(0, 35, 7):
        byte = stream.read(1)[0]
        value |= (byte & 127) << shift
        if byte < 128:
            return value
    raise ValueError("invalid Wasm u32")


def name(stream):
    return stream.read(uleb(stream)).decode()


def inspect(path, kind, count):
    data = path.read_bytes()
    stream = BytesIO(data)
    assert stream.read(8) == b"\0asm\x01\0\0\0"
    sections = {}
    exports = {}
    metadata_bytes = 0
    while section := stream.read(1):
        start = stream.tell() - 1
        size = uleb(stream)
        payload = BytesIO(stream.read(size))
        if section == b"\x0a":
            code = size
        elif section == b"\x07":
            for _ in range(uleb(payload)):
                symbol = name(payload)
                entry_kind = payload.read(1)
                index = uleb(payload)
                if entry_kind == b"\0":
                    exports[symbol] = index
        elif section == b"\0":
            key = name(payload)
            if key.startswith("canic:endpoint:v1:") and ":probe_" in key:
                sections[key] = payload.read()
                metadata_bytes += stream.tell() - start
    probes = {f"probe_{i:02}" for i in range(1, count + 1)}
    assert set(sections) == {f"canic:endpoint:v1:{kind}:{p}" for p in probes}
    assert {x for x in exports if " probe_" in x} == {f"canister_{kind} {p}" for p in probes}
    assert len({exports[f"canister_{kind} {p}"] for p in probes}) == count
    assert "canister_init" in exports and "canister_update canic_establish_portable_session" in exports
    return len(data), code, metadata_bytes, sections, set(exports)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wasm-opt", default="wasm-opt")
    optimizer = parser.parse_args().wasm_opt
    root = Path(__file__).resolve().parents[2]
    out = root / "target/endpoint-size"
    out.mkdir(parents=True, exist_ok=True)
    print(subprocess.check_output([optimizer, "--version"], text=True).strip(), flush=True)
    print("kind count variant module code probe_metadata", flush=True)
    for kind in ("query", "update"):
        for count in (1, 2, 8):
            expected = None
            for variant in ("canic", "platform", "shared"):
                command = [
                    "cargo", "rustc", "--locked", "--offline", "--release",
                    "--config", 'profile.release.opt-level="z"',
                    "--config", 'profile.release.lto="fat"',
                    "--config", "profile.release.codegen-units=1",
                    "--config", 'profile.release.strip="symbols"',
                    "--manifest-path", "qualification/Cargo.toml",
                    "--target", "wasm32-unknown-unknown", "-p", "canic-auth-witness",
                    "--features", "session-mount", "--example", "endpoint-size",
                    "--message-format=json-render-diagnostics", "--",
                    "--cfg", f'endpoint_impl="{variant}"', "--cfg", f'probes="{count}"',
                ]
                if kind == "update":
                    command += ["--cfg", "probe_update"]
                messages = subprocess.check_output(command, cwd=root, text=True)
                artifacts = (json.loads(line) for line in messages.splitlines())
                raw, = (
                    Path(filename)
                    for artifact in artifacts
                    if artifact.get("target", {}).get("name") == "endpoint-size"
                    for filename in artifact.get("filenames", [])
                    if filename.endswith(".wasm")
                )
                path = out / f"{kind}-{count}-{variant}.wasm"
                subprocess.run([optimizer, str(raw), "-Oz", "--all-features", "-o", str(path)], check=True)
                total, code, metadata, records, exports = inspect(path, kind, count)
                if expected is None:
                    expected = records, exports
                assert (records, exports) == expected, "mismatched inspection records or exports"
                print(kind, count, variant, total, code, metadata, flush=True)


if __name__ == "__main__":
    main()
