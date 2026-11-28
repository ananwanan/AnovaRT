# SPDX-License-Identifier: Apache-2.0
"""Check M5's linked layout and mask coverage around the PSP handoff."""

import argparse
import subprocess
from pathlib import Path

from check_m2_elf import require, verify
from check_m3_elf import check
from check_m4_elf import instructions, ordered


def check_switch(dump):
    """Verify the initial and scheduled PSP commits under PRIMASK."""
    ordered(instructions(dump, "m4_svc"), [
        r"cpsid i", r"bl [^<]+<m4_first>", r"msr psp, r0", r"msr msp, r1",
        r"cpsie i", r"bx lr",
    ])
    ordered(instructions(dump, "m4_pendsv"), [
        r"cpsid i", r"mrs r0, psp", r"bl [^<]+<m4_select>", r"stmdb r1!",
        r"ldm\.w r0!", r"msr psp, r0", r"stmdb r1!", r"ldm\.w r0!",
        r"msr psp, r0", r"dsb", r"cpsie i", r"bx lr",
    ])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("--heap-bytes", type=int, default=0)
    parser.add_argument("--objdump", default="llvm-objdump")
    args = parser.parse_args()
    heap = bool(args.heap_bytes)
    _, symbols, _, _ = verify(args.elf, False, heap, True)
    for name in ("M5_COMPLETE", "M5_SUMMARY", "M5_PERF", "M5_REJECTED_CONTEXT"):
        require(name in symbols, f"Missing M5 result symbol {name}")
    check(args.elf, "tlsf" if heap else "no-heap", args.heap_bytes, task_context=True)
    dump = subprocess.check_output([
        args.objdump, "-d", "--disassemble-symbols=m4_svc,m4_pendsv,m4_probe_registers",
        str(args.elf)
    ], text=True)
    check_switch(dump)
    ordered(instructions(dump, "m4_probe_registers"), [
        r"cpsid i", r"bl [^<]+<m5_probe_rotate>", r"sub sp, #0x4", r"str r3, \[r2\]",
        r"cpsie i", r"mrs r0, apsr",
    ])
    print("  M5 stack commit and register fixture instruction checks passed.")


if __name__ == "__main__":
    main()
