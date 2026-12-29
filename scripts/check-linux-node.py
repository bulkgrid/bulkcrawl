"""Reject incompatible native builds before they enter the npm release."""
import re
import subprocess
import sys
from pathlib import Path


def check_abi(path):
    report = subprocess.check_output(
        ["readelf", "--wide", "--version-info", str(path)], text=True,
    )
    versions = {tuple(map(int, v.split("."))) for v in re.findall(r"\bGLIBC_([0-9.]+)\b", report)}
    if not versions or max(versions) > (2, 28) or "GLIBC_PRIVATE" in report:
        raise ValueError(f"{path} requires unexpected glibc symbols: {sorted(versions)}")
    print(f"{path} highest required GLIBC version {'.'.join(map(str, max(versions)))}")


if __name__ == "__main__":
    check_abi(Path(sys.argv[1]))
