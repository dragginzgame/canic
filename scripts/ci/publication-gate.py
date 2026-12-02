"""Select Canic's release checks against a completed same-host publication."""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile

ROOT = Path.cwd()
ENV = os.environ
SOURCE = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
GROUP = ENV["RELEASE_GROUP"]
STAGES = sys.argv[2:]
TOOLS_CHECKS = {"lint", "journey-test", "publication-test"}
DISPLAY = {"crates/canic-cli/src/status/management.rs", "crates/canic-cli/src/status/store.rs",
           "crates/canic-cli/src/status/tests.rs", "releases/tools/CHANGELOG.md"}
METADATA = {"Cargo.toml", "Cargo.lock", "qualification/Cargo.lock",
            "crates/canic-host/Cargo.toml", "crates/canic-cli/Cargo.toml"}
RECEIPT = "canic-full-gate.json"


def output(*args):
    return subprocess.check_output(args).decode().strip()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False) + "\n"


def sha(path):
    with path.open("rb") as source:
        digest = hashlib.sha256()
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
        return digest.hexdigest()


def context():
    # Only qualify the host/tool configuration for which we have an installed witness.
    machine = Path("/etc/machine-id")
    if platform.system() != "Linux" or platform.machine() != "x86_64" or not machine.is_file():
        return None
    server = Path(ENV.get("IC_TESTKIT_SERVER_DIRECTORY", "target/qualification/server/prepared"))
    signer = ROOT / ".tools/ic/bin/icp"
    if not signer.is_file() or not re.fullmatch("[a-fA-F0-9]{32}", machine.read_text().strip()):
        return None
    cargo_home = Path(ENV.get("CARGO_HOME", Path.home() / ".cargo"))
    configs = [cargo_home, *(parent / ".cargo" for parent in (ROOT, *ROOT.parents))]
    config_hashes = [sha(path) for directory in configs for name in ("config.toml", "config")
                     if (path := directory / name).is_file()]
    settings = {k: v for k, v in ENV.items()
                if k.startswith(("RUST", "CARGO_PROFILE_", "CARGO_BUILD_", "CARGO_TARGET_", "CC_", "CFLAGS"))
                or k in ("CARGO_ENCODED_RUSTFLAGS", "CC", "CXX", "LDFLAGS")}
    inputs = [sha(machine), platform.release(), output("rustc", "-vV"), output("cargo", "-Vv"),
              sha(server / "pocket-ic"), sha(signer), config_hashes, settings, STAGES]
    return hashlib.sha256(canonical(inputs).encode()).hexdigest()


def read(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 65536:
        raise ValueError("missing or invalid evidence")
    return path.read_bytes()


def completed(selection, host):
    attempt = selection.parent / ("publish." + selection.name)
    if selection.is_symlink() or attempt.is_symlink():
        return None
    source = read(selection / "source").decode().strip()
    if not re.fullmatch("(?:[a-f0-9]{40}|[a-f0-9]{64})", source):
        return None
    packages = read(selection / "packages.nul").decode().split("\0")
    if packages.pop() != "" or not packages:
        return None
    cwd = read(attempt / "cwd").decode().rstrip("\n")
    expected = {"source": source, "attempt": str(attempt), "packages": packages, "host": host, "cwd": cwd}
    if read(selection / RECEIPT) != canonical(expected).encode():
        return None
    intent = ["publish", source, "crates-io", *packages]
    if read(attempt / "intent") != ("\n".join(intent) + "\n").encode():
        return None
    args = ["cargo", "publish", "--locked", "--registry", "crates-io",
            *[arg for pkg in packages for arg in ("--package", pkg)]]
    if read(attempt / "arguments") != ("\0".join(args) + "\0").encode():
        return None
    if read(attempt / "dispatch") != b"started\n" or read(attempt / "working-status") != b"\n":
        return None
    if any(read(attempt / name) != b"0\n" for name in ("status", "cargo-status", "log-status")):
        return None
    return source


def eligible(base, version):
    if subprocess.run(["git", "merge-base", "--is-ancestor", base, SOURCE]).returncode:
        return False
    names = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", base, SOURCE])
    changed = {os.fsdecode(name) for name in names.split(b"\0") if name}
    if changed - DISPLAY - METADATA:
        return False
    # Reject deletes, new executable modes and redirected files even at known paths.
    if any(not (ROOT / p).is_file() or (ROOT / p).is_symlink() or os.access(p, os.X_OK) for p in changed):
        return False
    metadata = changed & METADATA
    if not metadata:
        return True
    # Reproduce only the version transaction, using the same supplier as release-prepare.
    # A supplier change or extra manifest/lock edit must compare unequal.
    with tempfile.TemporaryDirectory(dir="target", prefix="tools-projection.") as directory:
        with tempfile.TemporaryFile() as archive:
            subprocess.run(["git", "archive", base], stdout=archive, check=True)
            archive.seek(0)
            subprocess.run(["tar", "-xf", "-", "-C", directory], stdin=archive, check=True)
        subprocess.run(["bash", "scripts/ci/release-group.sh", "project-tools", directory, version], check=True)
        return all((Path(directory) / p).read_bytes() == Path(p).read_bytes() for p in METADATA)


def baseline(selection, host, version):
    for receipt in selection.parent.glob("selection.*/" + RECEIPT):
        try:
            base = completed(receipt.parent, host)
            if base and eligible(base, version):
                return base
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            print(f"Cannot admit {receipt.parent.name}: {error}", file=sys.stderr)
    return None


def narrow(selection, base):
    # Shared tooling validates the exhaustive plan and checkpoints it throughout dispatch.
    with tempfile.TemporaryDirectory(dir="target", prefix="tools-plan.") as directory:
        work = Path(os.path.relpath(directory, ROOT))
        policy = work / "policy.json"
        plan = work / "plan.json"
        groups = json.loads(Path("ci/cargo-release-groups.json").read_text())["groups"]
        policy.write_text(canonical({"schema": 1, "groups": [g["name"] for g in groups], "stages": STAGES}))
        rows = [{"target": stage, "required": stage in TOOLS_CHECKS,
                 "reason": "CLI checks and installed consumers" if stage in TOOLS_CHECKS else
                           f"Runtime and supplier qualification inputs unchanged since {base}"} for stage in STAGES]
        render_inputs = sorted(name for name in DISPLAY if Path(name).is_file())
        plan.write_text(canonical({"schema": 1, "source": SOURCE, "group": GROUP, "scope": "group",
                                   "policy": str(policy), "inputs": ["Makefile", "ci/cargo-release-groups.json",
                                   "Cargo.lock", "qualification/Cargo.lock", "scripts/ci/publication-gate.py",
                                   "scripts/ci/release-group.sh", *render_inputs], "stages": rows}))
        subprocess.run(["bash", "vendor/toko-tooling/scripts/ci/run-validation-targets.sh", "--plan", str(plan)],
                       env=dict(ENV, RELEASE_SOURCE=SOURCE, VALIDATION_REPOSITORY_ROOT=str(ROOT),
                                VALIDATION_LOG_DIR=str(selection)), check=True)


def main():
    selection = Path(ENV["CARGO_PUBLISH_SELECTION_DIR"]) if ENV.get("CARGO_PUBLISH_SELECTION_DIR") else None
    host = context() if selection else None
    if selection and read(selection / "source") != (SOURCE + "\n").encode():
        raise ValueError("publication source differs from checkout")
    packages = read(selection / "packages.nul").decode().split("\0")[:-1] if selection else []
    requested = [p.split("@")[0] for p in packages]
    standard = (ENV.get("CARGO_PUBLISH_REGISTRY") == "crates-io" and
                not any(ENV.get(k) for k in ("CARGO_PUBLISH_FEATURES", "CARGO_PUBLISH_MANIFEST_PATH", "CARGO_PUBLISH_TARGET_DIR")) and
                all(ENV.get(k, "0") == "0" for k in ("CARGO_PUBLISH_ALL_FEATURES", "CARGO_PUBLISH_NO_DEFAULT_FEATURES")))
    whole_group = requested == ENV.get("CARGO_PUBLISH_PACKAGES", "").split()
    if GROUP == "tools" and host and standard and whole_group:
        version = next(p.split("@")[1] for p in packages if p.startswith("canic-cli@"))
        base = baseline(selection, host, version)
        if base:
            print(f"Tools status presentation qualified against full release {base}.", flush=True)
            narrow(selection, base)
            if context() != host or output("git", "status", "--porcelain"):
                raise ValueError("qualification inputs changed during the tools gate")
            return
    print("Running full qualification (no applicable tools-only baseline).", flush=True)
    subprocess.run([sys.argv[1], "-j1", "lint"], check=True)
    subprocess.run([sys.argv[1], "-j1", *STAGES[1:]], check=True)
    if selection and host and standard and whole_group and ENV["CARGO_PUBLISH_MODE"] == "publish":
        if SOURCE != output("git", "rev-parse", "HEAD") or output("git", "status", "--porcelain") or context() != host:
            raise ValueError("qualification inputs changed during the full gate")
        with (selection / RECEIPT).open("x") as dst:
            dst.write(canonical({"source": SOURCE, "attempt": ENV["CARGO_PUBLISH_ATTEMPT_DIR"],
                                 "packages": packages, "host": host, "cwd": str(ROOT)}))


if __name__ == "__main__":
    main()
