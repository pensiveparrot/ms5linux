# Experimental x86-64 boot prototype

Use only disposable VirtualBox guests. Never attach physical drives or personal data. One built-in ring-3 shell controls the entire test volume and can halt the VM. There is no authentication, second process or user fault containment.

## Reproduce on Windows

Run from the repository root with Python 3.13.17, rustc 1.100.1 for x86_64-pc-windows-gnu, its bundled LLD 23.1.5 and VirtualBox 7.2.24r175303. The builder looks under the default rustup toolchains directory. Set RUST_TOOLCHAIN to the toolchain directory to override it.

~~~powershell
python tools/build.py
python tools/test_build.py
python tools/smoke.py
~~~

The builder replaces build/ms5linux-x86_64.vdi. Keep it pristine. The runner makes disposable copies with unique media IDs, registers fresh headless machines, collects COM1 over loopback, powers off and removes its fixtures. Each VM uses EFI64, two CPUs, 4096 MiB RAM, VMSVGA with 128 MiB, SATA port zero and no NIC. The display announces the serial port. Only COM1 accepts commands at 115200 8N1. Use help, pwd, ls, write NAME TEXT, cat NAME, rm NAME, ticks or halt. Halt stops the CPU and leaves power control to VirtualBox.

## Evidence on one Windows host

Two successive builds produced VDI SHA-256 `b46f06f63cbfc2cf6a264751e9b5309a94d28e34d27a9c7d9094066072c0e93a`. Six VirtualBox boots passed. See build/manifest.json for input and artifact hashes, build/boot.map for symbols and the following generated transcripts.

- **write.log** shows EFI exit, memory map processing, initial absence, a random marker, ATA flushes, directory listing, overwrite and removal. A sixth file, invalid path and oversized line are rejected.
- **restart.log** shows the same marker, updated text and persistent deletion after power-off in a new VM.
- **recover.log** shows rollback to the previous text after a byte flip in the newest snapshot.
- **repaired.log** confirms that a fresh write after recovery survives a cold boot.
- **control.log** shows absence on an independent copy of the pristine image.
- **invalid.log** shows FAIL root-fs before the prompt after corruption of both snapshots.

## Implementation and review notes

The project sources in boot, user and tools were authored here. Python standard library packing and CRC routines run only on the build host. The sparse writer allocates touched MiB blocks and a block map, producing a 7 MiB file for a 128 MiB virtual disk. The GPT contains a 96 MiB FAT32 ESP and a two-sector text volume. The writer supports this layout only.

Rust provides bounded slices and direct access to the EFI calling convention and device registers. Rust emits separate freestanding kernel and shell objects. LLD links each alone with default libraries disabled. The builder rejects PE imports in both programs and unexpected symbol origins in the kernel link map. A negative test wraps the object in a static library and confirms rejection. boot/memory.rs supplies compiler memory routines. Inlined compiler and core operations still need provenance review. This is preliminary evidence. Nix pinning, independent builds, broader dependency checks and human review remain open.

boot/main.rs takes the UEFI memory map into a 128 KiB static buffer and retries stale keys up to three times. It exits boot services, disables maskable interrupts and passes the map and stride to boot/paging.rs. The unsigned image requires x86-64 NX support and four-level paging.

The bootstrap allocator trusts disjoint firmware descriptors. It takes 2,056 conventional frames between 1 MiB and 4 GiB for page tables and three more for the shell. It never frees them. The boot CPU identity maps the low 4 GiB with supervisor-only 4 KiB pages. Code is read-only and executable. Remaining mapped pages are writable and non-executable. Page zero and the page below the 64 KiB kernel stack are absent. This broad identity map includes reserved regions. It is specific to this VM and provides no isolation between kernel components.

The handoff loads CR3 and switches RSP to the aligned stack top before calling kernel::start using the Win64 ABI with 32 bytes of shadow space. boot/traps.rs installs the GDT, TSS and IDT with a shared 16 KiB emergency stack. The page fault handler returns with IRETQ only for the three expected fault sites. Each boot checks a supervisor write to code, a read of the guard page and an instruction fetch from data. Check the serial log for both trap-14 success lines before storage initialization. An unexpected fault stops execution. Nested faults and faults during the initial table switch have no reliable recovery. The kernel starts one built-in shell after mounting storage.

### User task and prototype ABI 1

tools/build.py links user/shell.rs at 4 GiB, checks section bounds and permissions, and embeds two pages plus the entry offset. Relative to that base, offset 0x1000 maps user code RX, 0x2000 maps constants read-only and 0x4000 maps a writable non-executable stack. The intervening guard and all other user pages are absent. Low identity mappings remain supervisor-only. The kernel and shell share a page-table root. boot/task.rs enters user mode through IRETQ with interrupts enabled, IOPL zero and Win64 stack alignment.

The native shell calls INT 0x80 with the operation in RCX, buffer address in RDX and length in R8. RAX returns the result or all ones on rejection. Win64 volatile registers may change. The gate checks the saved user code selector and switches to a dedicated 32 KiB IST2 stack. This private interface has no Linux ABI compatibility.

- **0** waits for one COM1 byte. When the FIFO is empty, the CPU halts until an interrupt wakes it.
- **1** prints a byte string and returns its length.
- **2** submits a printable filesystem command and returns the submitted length. The kernel prints results and errors directly.
- **3** reads the count of delivered local APIC ticks. The shell displays it in hexadecimal. The count is uncalibrated and may miss time during long kernel calls.
- **4** halts the machine. This authority is specific to the single test shell.

Calls 1 and 2 accept 1 through 112 bytes wholly inside the constants or stack page. The task cannot change mappings during a call. Before displaying a prompt the shell checks rejection of unknown calls, supervisor addresses, page crossings, integer wraparound, empty buffers and oversized buffers. The smoke runner checks tick advancement across an edited input line on every successful mount.

The supported VM uses xAPIC at 0xfee00000. Vector 64 increments the tick counter on IST1 and acknowledges the interrupt. The legacy PIC is masked. Only the boot CPU runs. Unhandled user faults halt the guest. Register state isolation between multiple tasks, time calibration and interrupt-driven serial input remain open.

### Persistent storage

boot/disk.rs uses a single aligned 4 KiB DMA page below 4 GiB and one outstanding command. It checks the partition ID and extent before reading sectors 198656 and 198657. Older one-sector marker disks fail this check. Preserve those separately and use the previous monitor to read out the marker before rebuilding.

boot/fs.rs selects the highest valid generation. Each 512-byte snapshot contains the eight-byte MS5FS001 signature, a little-endian generation counter, 16 reserved bytes, five records and a CRC32. Each record holds a 16-byte name and 80 bytes of printable ASCII text, padded with zeros. Names allow letters, digits, dots, underscores and hyphens. Empty values are unsupported. Lookup scans at most five records. On mutation the kernel writes and flushes the alternate sector. A failed write stops the monitor. One damaged copy allows recovery with possible loss of the last change. If both fail validation, preserve the disk for inspection and start with a fresh build. CRC checks are for accidental corruption only. Actual power interruption during a write remains untested.

Next gates include verified boot, reclaimable page allocation, multitasking, isolated process address spaces and a general filesystem. No physical hardware, installer, desktop, MS5P, foreign application runtime or native VM host has been qualified.
