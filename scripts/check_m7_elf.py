# SPDX-License-Identifier: Apache-2.0
"""Verify the STM32 M7 image, exception bridge and static resource limits."""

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
    parser.add_argument("--heap-bytes", type=int, choices=(0, 12288), default=0)
    parser.add_argument("--objdump", default="llvm-objdump")
    parser.add_argument("--m10-probe", action="store_true")
    parser.add_argument("--m11", action="store_true")
    args = parser.parse_args()

    check_m7(args.elf, args.heap_bytes, args.objdump, args.m10_probe or args.m11)


def check_m7(elf, heap_bytes, objdump, m10_probe=False):
    heap = bool(heap_bytes)
    sections, symbols, flash_segments, _ = verify(elf, False, heap, True)
    for name in ("M7_STATUS", "M7_LAYOUT", "m4_irq", "M5_REJECTED_CONTEXT", "M5_PERF"):
        require(name in symbols, f"Missing M7 integration symbol {name}")
    for name in ("M5_COMPLETE", "M6_STATUS"):
        require(name not in symbols, f"Earlier validation workload linked: {name}")
    check(elf, "tlsf" if heap else "no-heap", heap_bytes, task_context=True)
    dump = subprocess.check_output([
        objdump, "-d", "--disassemble-symbols=m4_svc,m4_pendsv", str(elf)
    ], text=True)
    check_switch(dump)

    address = symbols["M7_LAYOUT"]
    names = ("TaskId", "TCB", "Scheduler", "waiter", "wait FIFO", "registry entry",
             "IPC storage", "timer service state", "timer service stack")
    size = 4 * len(names)
    for header in sections.values():
        if header[1] == 1 and header[3] <= address <= header[3] + header[5] - size:
            offset = header[4] + address - header[3]
            sizes = struct.unpack_from("<" + "I" * len(names), elf.read_bytes(), offset)
            break
    else:
        raise SystemExit("M7 layout record is absent from initialized storage")

    print("  " + ", ".join(f"{name}={n} bytes" for name, n in zip(names, sizes)))
    _, _, scheduler, _, _, _, ipc, timers, service_stack = sizes
    require(ipc >= 48 * 32, "IPC backing storage is smaller than the configured pool")
    require(scheduler + timers + service_stack <= 8192, "M7 scheduler and service exceed 8 KiB")
    stack_regions = sorted(
        (symbols[f"M7_{name}_STACK"], length, name)
        for name, length in (
            ("CONTROLLER", 4096 if m10_probe else 3072),
            ("IDLE", 512), ("SERVICE", service_stack), ("WORKERS", 4096)
        )
    )
    require(service_stack == 1024, "Unexpected timer service stack budget")
    end = symbols["__bss_start"]
    for start, length, name in stack_regions:
        require(start % 8 == 0 and end <= start <= symbols["__bss_end"] - length,
                f"Bad or overlapping PSP region for {name}")
        end = start + length
        print(f"  {name} PSP backing [{start:#010x}, {end:#010x})")
    print("  M7 layout and exception bridge checks passed.")
    return sections, symbols, flash_segments


if __name__ == "__main__":
    main()
