#!/usr/bin/env python3
"""Build the subsetted Noto Sans SC font for `kvm-web`.

Scans `Client/crates/kvm-ui/src/i18n.rs` for all UI strings, merges ASCII,
common punctuation/symbols, and the first 3,500 common Simplified Chinese
characters (GB2312 Level-1 Hanzi, 3,755 chars) so UI text, custom shortcut
names, and Chinese capture-card device names render without tofu blocks while
keeping the static font compact (~700 KB).

Usage:
    python3 scripts/subset_font.py [--source /path/to/NotoSansCJK-Regular.ttc] [--font-number 2]
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
I18N_RS = ROOT.parent / "kvm-ui" / "src" / "i18n.rs"
DEFAULT_OUTPUT = ROOT / "assets" / "fonts" / "NotoSansSC-subset.ttf"

DEFAULT_SOURCES = [
    (Path("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"), 2),
    (Path("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"), 2),
    (Path("/usr/share/fonts/truetype/noto/NotoSansSC-Regular.ttf"), None),
]


def collect_gb2312_level1_hanzi() -> set[str]:
    """Decode GB2312 Level-1 Hanzi (zones 16-55, 3,755 common Simplified Chinese chars)."""
    chars: set[str] = set()
    for zone in range(16, 56):
        max_pos = 89 if zone == 55 else 94
        for pos in range(1, max_pos + 1):
            raw = bytes([zone + 0xA0, pos + 0xA0])
            try:
                ch = raw.decode("gb2312")
            except UnicodeDecodeError:
                continue
            if len(ch) == 1:
                chars.add(ch)
    return chars


def collect_i18n_chars(path: Path) -> set[str]:
    """Extract all non-ASCII characters and printable ASCII from `i18n.rs`."""
    text = path.read_text(encoding="utf-8")
    chars: set[str] = set()
    for ch in text:
        code = ord(ch)
        if 0x20 <= code <= 0x7E or code >= 0xA0:
            chars.add(ch)
    # Also scan any other .rs files in kvm-ui and kvm-core just in case.
    for extra_dir in [path.parent, ROOT.parent / "kvm-core" / "src"]:
        for rs in extra_dir.glob("*.rs"):
            content = rs.read_text(encoding="utf-8")
            for ch in re.findall(r"[^\x00-\x7F]", content):
                chars.add(ch)
    return chars


def collect_common_symbols() -> set[str]:
    """Full-width CJK punctuation, arrows, status glyphs, and math symbols."""
    chars: set[str] = set()
    # Printable ASCII
    for code in range(0x20, 0x7F):
        chars.add(chr(code))
    # Latin-1 supplement & general punctuation
    for start, end in [
        (0x00A0, 0x00FF),
        (0x2010, 0x2027),  # dashes, quotes, ellipsis, bullets
        (0x2190, 0x2199),  # arrows
        (0x25A0, 0x25CF),  # geometric shapes
        (0x2713, 0x2718),  # check/cross marks
        (0x3000, 0x303F),  # CJK symbols and punctuation
        (0xFF01, 0xFF5E),  # fullwidth ASCII variants
    ]:
        for code in range(start, end + 1):
            chars.add(chr(code))
    return chars


def resolve_source(explicit: str | None, font_number: int | None) -> tuple[Path, int | None]:
    if explicit:
        return Path(explicit), font_number
    for path, default_idx in DEFAULT_SOURCES:
        if path.exists():
            return path, font_number if font_number is not None else default_idx
    raise FileNotFoundError(
        "No Noto Sans SC / Noto Sans CJK Regular source font found. "
        "Pass --source /path/to/NotoSansSC-Regular.ttf or install fonts-noto-cjk."
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Subset Noto Sans SC for kvm-web")
    parser.add_argument("--source", help="Path to source Noto Sans SC / CJK font (.ttf/.otf/.ttc)")
    parser.add_argument(
        "--font-number",
        type=int,
        default=None,
        help="TTC face index (2 = Noto Sans CJK SC in NotoSansCJK-Regular.ttc)",
    )
    parser.add_argument("--output", default=str(DEFAULT_OUTPUT), help="Output font path")
    args = parser.parse_args()

    source, font_number = resolve_source(args.source, args.font_number)
    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)

    chars = collect_common_symbols() | collect_gb2312_level1_hanzi() | collect_i18n_chars(I18N_RS)
    unicodes = ",".join(f"U+{ord(ch):04X}" for ch in sorted(chars))

    cmd = [
        "pyftsubset",
        str(source),
        f"--output-file={output}",
        f"--unicodes={unicodes}",
        "--no-hinting",
        "--drop-tables+=vhea,vmtx,VORG,BASE",
    ]
    if font_number is not None and source.suffix.lower() in {".ttc", ".otc"}:
        cmd.append(f"--font-number={font_number}")

    print(f"Subsetting {source} ({len(chars)} code points) -> {output}")
    subprocess.run(cmd, check=True)
    size_kb = output.stat().st_size / 1024.0
    print(f"Done: {output} ({size_kb:.1f} KB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
