"""Compile the Strata API and reject incompatible changes to v1."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from google.protobuf import descriptor_pb2, timestamp_pb2
from wire import compatible, surface

ROOT = Path(__file__).resolve().parents[1] / "contracts"
OUTPUT = ROOT / "strata.pb"
Descriptor = descriptor_pb2.FileDescriptorSet


def compile_contract():
    imports = Descriptor()
    timestamp_pb2.DESCRIPTOR.CopyToProto(imports.file.add())
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "imports.pb"
        target = Path(directory) / "strata.pb"
        source.write_bytes(imports.SerializeToString())
        subprocess.run([
            os.getenv("PROTOC", "protoc"), "-I.", "--experimental_allow_proto3_optional",
            f"--descriptor_set_in={source}", "--include_imports", f"--descriptor_set_out={target}",
            *sorted(str(p.relative_to(ROOT)) for p in (ROOT / "strata/v1").glob("*.proto")),
        ], cwd=ROOT, check=True)
        files = Descriptor.FromString(target.read_bytes())
        files.file.sort(key=lambda f: f.name)
        return files


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--update", action="store_true")
    parser.add_argument("--base", type=Path, action="append", default=[])
    args = parser.parse_args()
    compiled = compile_contract()
    surface(compiled)
    for base in args.base:
        compatible(Descriptor.FromString(base.read_bytes()), compiled)
    if args.update:
        OUTPUT.write_bytes(compiled.SerializeToString(deterministic=True))
    else:
        saved = Descriptor.FromString(OUTPUT.read_bytes())
        if saved != compiled:
            raise SystemExit("Run python3 ci/contract.py --update and review the descriptor")
    print("Verified Strata v1 descriptor")
