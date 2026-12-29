"""Compile the sample native plugin and stage plugins next to the executable."""

from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "plugins-src" / "sample_date.rs"
NATIVE_DIR = ROOT / "plugins" / "sample.date"
DLL = NATIVE_DIR / "sample_date.dll"
TARGETS = [
    ROOT / "target" / "release" / "plugins",
    ROOT / "dist" / "SideWheel" / "plugins",
]


def main() -> None:
    subprocess.run(
        [
            "rustc",
            "--edition=2021",
            "--crate-type=cdylib",
            "-C",
            "opt-level=s",
            "-C",
            "panic=abort",
            "-C",
            "strip=symbols",
            str(SRC),
            "-o",
            str(DLL),
        ],
        check=True,
    )
    print(f"compiled {DLL} ({DLL.stat().st_size} bytes)")
    for target in TARGETS:
        target.mkdir(parents=True, exist_ok=True)
        for name in ("sample.pack", "sample.date"):
            dest = target / name
            if dest.exists():
                shutil.rmtree(dest)
            shutil.copytree(ROOT / "plugins" / name, dest)
        print(f"staged plugins in {target}")


if __name__ == "__main__":
    main()
