# SPDX-License-Identifier: Apache-2.0
"""Verify M6's linked profile and shared Cortex-M3 context-switch bridge."""

import argparse
import struct
import subprocess
from pathlib import Path

from check_m2_elf import require, verify
from check_m3_elf import check
from check_m5_elf import check_switch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("--heap-bytes", type=int, default=0)
    parser.add_argument("--objdump", default="llvm-objdump")
    args = parser.parse_args()

    heap = bool(args.heap_bytes)
    sections, symbols, _, _ = verify(args.elf, False, heap, True)
    for name in ("M6_STATUS", "M6_LAYOUT", "m4_irq", "M5_REJECTED_CONTEXT", "M5_PERF"):
        require(name in symbols, f"Missing M6 integration symbol {name}")
    require("M5_COMPLETE" not in symbols, "M5 workload linked into M6")
    check(args.elf, "tlsf" if heap else "no-heap", args.heap_bytes, task_context=True)
    dump = subprocess.check_output([
        args.objdump, "-d", "--disassemble-symbols=m4_svc,m4_pendsv", str(args.elf)
    ], text=True)
    check_switch(dump)
    address = symbols["M6_LAYOUT"]
    names = ("TaskId", "TCB", "Scheduler", "waiter", "wait FIFO", "registry entry",
             "Mutex<()>", "Semaphore", "EventFlags")
    size = 4 * len(names)
    for header in sections.values():
        if header[1] == 1 and header[3] <= address <= header[3] + header[5] - size:
            offset = header[4] + address - header[3]
            sizes = struct.unpack_from("<" + "I" * len(names), args.elf.read_bytes(), offset)
            print("  " + ", ".join(f"{name}={n} bytes" for name, n in zip(names, sizes)))
            break
    else:
        raise SystemExit("M6 layout record is absent from initialized storage")
    print("  M6 integration and context-switch checks passed.")


if __name__ == "__main__":
    main()
