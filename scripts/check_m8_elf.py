# SPDX-License-Identifier: Apache-2.0
"""Verify an M8 board image and compare it with a matching M7 profile."""

import argparse
import re
import struct
import subprocess
from pathlib import Path

from check_m2_elf import require
from check_m7_elf import check_m7


def no_heap_symbols(elf, nm):
    linked = subprocess.check_output(
        [nm, "--defined-only", "--demangle", str(elf)], text=True
    )
    undefined = subprocess.check_output(
        [nm, "--undefined-only", str(elf)], text=True
    )
    require(not undefined.strip(), "Unexpected unresolved symbols in No Heap ELF")
    allocation = re.compile(
        r"\balloc::|\bGlobalAlloc\b|\bTlsf\b|__rust_.*alloc|"
        r"\b(?:malloc|calloc|realloc|free|aligned_alloc|memalign|sbrk)\b"
    )
    require(not allocation.search(linked), "Linked dynamic allocator code in No Heap ELF")


def layout_record(elf, sections, address):
    for header in sections.values():
        if header[1] == 1 and header[3] <= address <= header[3] + header[5] - 28:
            offset = header[4] + address - header[3]
            return struct.unpack_from("<7I", elf.read_bytes(), offset)
    raise SystemExit("M8 layout record is absent from initialized storage")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--heap-bytes", type=int, choices=(0, 12288), default=0)
    parser.add_argument("--objdump", default="llvm-objdump")
    parser.add_argument("--nm", default="llvm-nm")
    args = parser.parse_args()

    sections, symbols, flash = check_m7(args.elf, args.heap_bytes, args.objdump)
    require("M8_LAYOUT" in symbols and "M8_STATUS" in symbols, "Missing M8 diagnostics")
    require(sections[".bss"][3] <= symbols["M8_STATUS"] < symbols["__bss_end"],
            "M8_STATUS must be in BSS")
    sizes = layout_record(args.elf, sections, symbols["M8_LAYOUT"])
    devices, claims, registry, resources, entry, handle, record = sizes
    require((devices, claims) == (8, 32), "Unexpected board capacities")
    require(0 < resources < registry <= 4096, "Invalid M8 static budget")
    require(devices * entry + resources <= registry and claims * record <= resources
            and 0 < handle <= 16, "Invalid M8 table layout")
    print("  " + ", ".join(f"{name}={value}" for name, value in zip(
        ("devices", "claims", "registry", "resources", "entry", "handle", "claim"), sizes
    )))
    if args.heap_bytes == 0:
        no_heap_symbols(args.elf, args.nm)
    if args.baseline:
        base, base_symbols, base_flash = check_m7(args.baseline, args.heap_bytes, args.objdump)
        require("M8_LAYOUT" not in base_symbols, "Expected an M7 baseline image")
        delta_data = sections[".data"][5] - base[".data"][5]
        delta_bss = sections[".bss"][5] - base[".bss"][5]
        delta_flash = sum(size for _, size in flash) - sum(size for _, size in base_flash)
        require(delta_data + delta_bss <= 4096, "M8 exceeds the 4 KiB static delta budget")
        require(delta_flash <= 16384, "M8 exceeds the 16 KiB Flash delta target")
        print(f"  M8 delta Flash={delta_flash:+} .data={delta_data:+} .bss={delta_bss:+}")
    else:
        print("  Relative Flash and static SRAM budgets were not checked (no --baseline).")
    print("  M8 ELF checks passed.")


if __name__ == "__main__":
    main()
