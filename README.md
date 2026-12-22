# ms5linux

A design for an independently written, Linux-compatible desktop operating system. The target is a daily driver with a red and black desktop, built-in productivity tools, compatibility with Linux, Windows and macOS applications, and peer communication during Internet outages.

**Experimental boot prototype.** [Build and test the VDI](BOOT.md) in disposable VirtualBox machines only. A first-party EFI loader enters a small kernel with its own page tables, a guarded stack, a local APIC timer, a ring-3 shell with a framebuffer console and PS/2 keyboard input and a persistent volume for 32 text files of up to 240 bytes each. Type directly in the VirtualBox window or connect through COM1. Use `display` for console dimensions. Select `layout uk`, `layout dvorak` or `layout us`. Press F1 to restore US input. To insert a euro sign, press F2, type 20AC and press Enter. [The console](BOOT.md#keyboard-layouts-and-display-checks) displays Latin-1 and keeps supported accents with their letters during Backspace. Files retain the original UTF-8 bytes. Use `shutdown` to flush the disk and power off the tested VirtualBox guest. Use `apps` to list the disk programs. Try `calc 6 * 7`, `wc NAME` or `grep NAME TEXT`. Run `pair calc 6 * 7 | wc NAME` to launch two independent programs. A timer schedules the shell and up to four children with private address spaces. Run `irqs` to check keyboard and serial interrupts, input queue overflows and SATA command completions. Use `mem` to show the free 4 KiB frame count in hexadecimal. Run `probe` to test private memory and fault recovery. Try `pair vmem tls A | vmem tls B` to check thread-local storage across task switches. Use `run vmem` to check demand paging and copy-on-write from the shared zero page. [Add native programs](BOOT.md#adding-a-native-program) to a fresh VDI without rebuilding the kernel. There is no general program loader, general filesystem, installer, desktop or application compatibility yet.

**[Live ISO](BOOT.md#live-iso).** Boot build/ms5linux-x86_64.iso in a disposable EFI64 VirtualBox machine without a hard disk. Try the shell and four native programs offline. Files disappear on restart.

**[Experimental installer](BOOT.md#experimental-installer-iso).** A separate installer ISO writes a persistent guest to a new 64 GiB test VDI created with tools/prepare_target.py. Use disposable VirtualBox machines only. Check the target ID before confirming. Use the [recovery ISO](BOOT.md#recovery-iso) on a disposable clone to inspect either valid file generation in RAM. For a damaged installed disk, [restore a text snapshot to a new VDI](BOOT.md#offline-file-recovery). It can resume a matching interrupted installation while the preparation marker survives. This prototype supports a fixed partition layout and has no account setup or general recovery tools.

**Offline disk editor.** [Create, inspect, validate and clone standalone VDIs](BOOT.md#offline-disk-editor) on the development host using Python. Fixed and dynamic disks work without a running hypervisor. [Read, write and recover individual sectors](BOOT.md#journaled-sector-writes) on a stopped test disk. The guest manager and desktop remain planned.

**Machine profiles.** [Create and review stopped machines](BOOT.md#offline-machine-profiles) with persistent CPU, RAM, disk, read-only ISO and boot settings. The host-side CLI checks resources and media. Its [installation and recovery presets](BOOT.md#installation-and-recovery-presets) prepare a new installer target or an independent recovery clone. Native execution remains open.

- [OS requirements](requirements.md) list proposed hardware profiles and acceptance criteria.
- [System design](design.md) explains boot, storage, application execution and the preinstalled Virtual Machine Manager.
- [Implementation tasks](tasks.md) break the work into milestones M0 through M6.
- [Limitations and remediation plan](REMEDIATIONS.md) tracks open decisions, practical fallbacks and evidence needed for each milestone.
- [Implementation specification](SPEC.md) covers the kernel, applications, package management, installer and release plan.
- [MS5P protocol draft](MS5P.md) defines offline communication, transport limits and interoperability tests.
- [Verification and VirtualBox plan](TESTING.md) defines the evidence required to ship and how to test future images.

The full M1 target is an x86-64 UEFI guest that boots from a VDI, opens a shell and preserves a file across a cold restart. The desktop and application compatibility milestones follow separately.
