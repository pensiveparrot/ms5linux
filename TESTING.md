# Verification and VirtualBox release plan

The [prototype tests](BOOT.md) cover a subset of M0 and M1. All release gates remain open. A passing result applies only to the recorded build and configuration.

## Deliverables

For the [experimental live ISO](BOOT.md#live-iso), run `python tools/test_build.py` after building. Check the El Torito checksum and EFI platform, volume length in both byte orders, FAT mirrors and boot file cluster chain. Compare the extracted EFI file with the live build and the embedded program records with the VDI. Run `python tools/live_smoke.py` to boot from optical media without a disk, then with a marked disposable 64 GiB dynamic control VDI. Each boot must start with an empty RAM session, run all four programs, retain the marker after a shell fault and power off through ACPI. Verify both media hashes after closing the VM. This covers live boot only. Installation and physical host qualification remain open.

For M1 publish the experimental VDI and applicable evidence only. From M2 onward publish a dynamically allocated standalone ms5linux-x86_64.vdi, a bootable ms5linux-x86_64.iso, signed checksums, source revision, dependency inventory, build instructions, machine settings, compatibility matrix, test report and recovery notes. Keep binaries in release storage. Never distribute personal accounts, passwords, signing secrets, machine IDs or reused host keys. Generate unique guest identities on first boot.

Produce the VDI from the same offline closure as the ISO. Partition a blank virtual drive, install the bootloader and system, reset first-boot state, shut down cleanly and export without snapshot parents or host paths. Verify the exported download on a second host. Provide an optional OVA only after testing import.

## Current console check

Run the [boot prototype suite](BOOT.md) on the Windows test profile. In a disposable EFI VM with PS/2 input, check that a corrected command, an application list and a calculation appear on both the framebuffer and COM1. Check [input interrupts](BOOT.md#input-interrupts) with `irqs`. Require nonzero PS/2 and COM1 counts, a rising serial count during the workload and zero queue overflows. Repeat with the UART disabled and compare both screenshots. Test [additional keyboard layouts and display modes](BOOT.md#keyboard-layouts-and-display-checks) at 800 by 600 and 1280 by 1024. Verify UK punctuation, pound and negation signs, F2 hexadecimal input, Dvorak letters, Caps Lock with Shift, extended Enter and F1 recovery by reading back a saved file. Reject unknown layouts without changing the selected map. Check framebuffer dimensions, scrolling and repeatable clear output. The host suite round-trips every Unicode scalar through the guest decoder and checks all two-byte inputs against the text rules. In the guest, write a UTF-8 line containing two-, three- and four-byte characters over COM1. Erase an extra four-byte character with Backspace. Check literal search, byte count and file contents after cold restart and shutdown. Attempt malformed, truncated, surrogate, out-of-range, C1 and over-limit input and verify the previous file survives. Desktop workflows remain open.

The host Unicode check verifies each Latin-1 bitmap and compares all 53 canonical accent pairs against Python's Unicode database. The guest uses first-party tables only. At 800 by 600 and 1280 by 1024 compare the composed and decomposed screenshots byte for byte. Type an extra x after e, delete x and add U+0301 both mid-line and at the last column. Require the original UTF-8 bytes on file read-back. Check that one Backspace each removes an accented letter, stacked marks, a flag, a skin-tone sequence, a variation sequence and a joined emoji. Read back the retained text after cold boot.

## Future VirtualBox quick start

These are proposed settings for the first x86-64 build. Publish the exact tested VirtualBox and host versions with each release.

1. Verify the release signature and checksum. Make a working copy of the VDI. Create a new 64-bit VM, skip unattended installation and enable EFI. Allocate two virtual CPUs, 4 GiB RAM and 128 MiB video memory.
2. Select VMSVGA with 3D disabled, SATA AHCI port 0 for the existing VDI, PS/2 input and an Intel PRO/1000 MT Desktop adapter. Begin with the cable disconnected. Disable shared folders, clipboard, drag-and-drop and USB passthrough. Use the EFI framebuffer until the display driver loads.
3. Boot the VDI directly without an ISO. At the first shell milestone run pwd, ls and a file creation test. At desktop milestones complete the local account wizard, open Explorer and save a text document. Shut down fully, restart and confirm the file survived.
4. Take a clean snapshot. Connect NAT for update tests. Use an isolated internal network with separate guest identities for MS5P and NAS tests. Record serial output and boot stage if startup fails.
5. For installer tests create a separate VM with an empty 64 GiB virtual disk and the ISO in its optical drive. Install offline, eject the ISO and cold boot. Never attach a raw host drive. Compare installed system contents with the release manifest.

## Dependency order and exit criteria

- **M0 — build foundation.** Define source layout, ABI documents, host Nix lock, reproducible cross-build, EFI image builder, serial test runner and dependency audit. Two clean hosts must produce identical unsigned payloads. Explain any differing packaging metadata.
- **M1 — persistent guest.** Boot EFI from VDI, initialize interrupts, memory, scheduler, ring-3 processes, AHCI and persistent files. Run a first-party shell. Verify isolation, cold restart and durable writes. Publish a clearly marked developer disk.
- **M2 — install and recover.** Boot ISO, install offline, create accounts, switch Nix profiles, interrupt an upgrade and restore the prior generation. Verify a second attached disk stays byte-identical.
- **M3 — local desktop.** Login, window management, dragon theme, licensed wallpaper, input, sound, settings, accessibility, file manager, editor, calculator and terminal pass user workflows without network.
- **M4 — connected workstation.** Pass browser, network, NAS, printing, development, media, office, backup and MS5P suites. Exercise real hardware and disconnected operation. Require independent security review before real credentials or sensitive documents.
- **M5 — compatibility.** Track Linux, Windows and macOS separately. Progress from command-line fixtures to graphical programs, GPU workloads, installers, updates, games and professional tools. Publish per-version gaps and translation overhead.
- **M6 — daily-driver candidate.** Complete the full declared matrix, physical device qualification, migration and recovery drills, extended usage trials, accessibility review and external audit. A release with missing mandatory cases stays experimental.

## Required suites

Assign each normative requirement a stable ID before implementation. Store the ID, preconditions, input fixtures, expected result, timeout and cleanup in the test inventory. A result must include commit, artifact digest, firmware, CPU, RAM, device IDs, host or guest versions, seed, duration, actual result and redacted evidence.

- **Boot and kernel.** Exercise low memory, multicore contention, interrupted syscalls, invalid user pointers, handle lifetime, deadlock detection, timer drift, process crashes, privilege boundaries and device removal. Confirm one failed application cannot halt the system. On the M1 guest, run [the scheduler probe](BOOT.md#scheduling-and-fault-recovery) before and after a shell restart. Require four independent completion results, private stacks, isolated heap pages and preserved R12 and XMM15 values. Check the boot-time partial allocation failure and compare `mem` before and after the workload. Include the 16-page quota, duplicate mapping, double unmap and zeroed reuse. Run [the thread-local tests](BOOT.md#thread-local-storage) in both slot orders. Require both offsets to survive a heap fault and timer preemption, then confirm clean startup after reuse and shell restart. Run [the demand paging checks](BOOT.md#anonymous-demand-paging) alone and with a sibling that accesses an unmapped page. Confirm the surviving program completes, the frame count recovers and the next launch succeeds. Repeat a pair of disk programs, then reject a damaged second program and verify the first produces no output. Confirm subsequent launches still work. Exercise [native extensions](BOOT.md#adding-a-native-program) on fresh copies using the same EFI. Verify discovery, a private initializer on each launch, no file snapshot, rejection of corrupted code and preservation of built-in names.
- **Storage and installer.** Run [the prototype shutdown and interruption tests](BOOT.md#interrupted-writes) on disposable VDIs. Verify guest power-off before harness cleanup. Check [SATA completions](BOOT.md#sata-completion-interrupts) for one mutation and suppress a flush notification on the diagnostic image. Require a timeout, failed transaction and recovery of the prior snapshot. Inject power loss at every durable transaction boundary. Test damaged media, disk-full writes, encrypted recovery, restore to a new disk, dual boot, mistaken target selection and cancellation. Compare checksums of unrelated volumes and restored files.
- **Desktop and apps.** Automate each workflow in SPEC.md with keyboard and pointer. Check reference screenshots, text scaling, screen reader output, Unicode, shortcuts, application restart, unsaved data recovery and concurrent audio. Validate exported files with independent readers.
- **Network.** Exercise IPv4-only, IPv6-only, dual stack, captive networks, expired certificates, flaky Wi-Fi, VPN transitions, NAS reconnect and offline boot. Run MS5P.md scenarios with both simulated and physical links.
- **Compatibility.** Maintain a corpus of legally available programs with versioned reference output from original platforms. Compare exit status, files, rendering, audio, accessibility and timings. A launch-only result is partial.
- **Security and reliability.** Run parser robustness tests, boundary checks, permission-denial tests, update authenticity tests, independent reviews, privacy inspection and recovery exercises. Include a 72-hour mixed workload, 100 cold boots and 100 suspend/resume cycles on applicable profiles.
- **Hardware.** Cover laptops, desktops, integrated and discrete graphics, wired and wireless networking, external displays, Bluetooth headsets, USB storage, printers and battery operation. Record unsupported functions per device.

## Native VM hosting suite

Run on ms5linux as the host. Record host build, CPU and firmware settings, guest ISO digest, disk variant, allocations, peak resource use and observed state transitions. Keep results separate from the external VirtualBox quick start.

The [host editor](BOOT.md#offline-disk-editor) covers part of VM-02. Run `python tools/test_vdi.py` for capacity limits, zero reads, reordered and damaged maps, alias exclusion, independent clones, interrupted writes and publication races. Run `python tools/smoke.py` after building to boot a fixed clone with and without COM1 and exercise persistence on a dynamic clone. On the Windows test host, VirtualBox reported 2 MiB and 10 MiB files for blank dynamic and fixed 8 MiB disks respectively. Windows denied read access to the two independently generated VirtualBox fixtures. Import of those files remains unverified.

For [sector recovery](BOOT.md#journaled-sector-writes), the host tests terminate a writer process immediately after each of the journal, data, metadata and journal-clear flushes on both disk variants. Reopen the image, inspect the pending sector, recover twice and compare the new payload and an earlier flushed sector. Simulate an out-of-space error after a partial block write and check that the map remains unpublished until recovery. Exercise reordered mappings, explicit zeros, a partially published map, an interrupted replay, invalid lengths, out-of-bounds requests, mismatched metadata and damaged journal bytes. The smoke suite writes a random marker in unpartitioned space at 110 MiB in the fixed control and dynamic persistence clones. Check it after the respective guest boots and media close. These tests cover the host editor. The guest filesystem power tests remain separate.

For the [profile CLI](BOOT.md#offline-machine-profiles), run `python tools/test_machine.py` with disposable registries. Compare a saved M2 profile across processes. Check review cancellation, resource limits, duplicate VDI IDs through aliases, media replacement, lock contention and failed publication. The optical fixture contains a descriptor signature only. After building, run `python tools/machine_smoke.py` to boot a registered clone twice on the external host with 1024 MiB RAM. Require a matching random marker after a fresh CLI process reopens the profile and check disk identity after detach and unregister. These checks leave native execution and physical host restart open.

1. **M3 / VM-01–02.** Disconnect the network and disable hardware virtualization. Open the preinstalled manager as a normal user. Verify a clear launch limitation. Create fixed and dynamic images, compare capacity with occupied space, read unwritten blocks as zeros and clone a marked image. Change the clone and confirm the source digest is unchanged. Verify a disposable copy in VirtualBox. Reject truncated maps, overlapping blocks, raw devices and a second writer through an alias.
2. **M4 / VM-03.** Cancel creation with an existing disk selected and verify its digest. Reject invalid CPU and memory requests. Save a valid M2 machine, restart the host and compare settings, disk identity and read-only ISO attachment.
3. **M5 / VM-04.** On each supported physical backend, install the M2 guest offline, release input, pause and resume. Write and flush a unique marker, shut down, eject the ISO and cold boot. Compare marker bytes and verify an untouched control lacks the marker. Repeat on both disk variants.
4. **M5 / VM-05.** Confirm no network adapter or host shares appear. Deny access from another local account. Exhaust a bounded test volume during a write, restore space and retry. Interrupt a worker during block allocation and restart through recovery. Verify prior flushed data, image consistency, released locks and host responsiveness. Test forced shutdown confirmation separately.
5. **M5 / VM-06.** Refuse deletion of running or referenced disks. Unregister a stopped machine and reopen its disk. Cancel deletion and verify unchanged bytes. Confirm deletion of an unreferenced disposable clone and verify the source and ISO remain intact.

At M6 rerun all five cases on every advertised host profile. Any missing mandatory result blocks daily-driver qualification.

## Provisional performance budgets

On a declared reference host with the proposed VM profile, target a cold desktop login screen within 15 seconds, idle memory below 1 GiB excluding reclaimable cache, idle CPU below 2% of allocated capacity and p95 input-to-visible-response below 50 ms. Target 60 Hz composition on accelerated hardware. Measure audio underruns, battery drain, boot I/O, NAS throughput, translation overhead and peak memory separately.

Record 30 trials with fixed workloads and cold/warm cache labels. Publish median, p95 and worst case. Investigate regressions exceeding 10% against the last accepted build. Revise budgets only with published rationale and retain prior measurements.

## Engineering checks

Apply [the engineering requirements](SPEC.md#8-engineering-requirements) to each change. Store the [review record](SPEC.md#87-required-review-record) with the revision under test.

- On each change, check formatting, compiler diagnostics, unused imports, unreachable code, duplication, dependencies and source provenance. Review flagged findings individually. Record scoped exceptions with justification and a review date. No exception may introduce outside code into the strict image.
- For affected components, run error and cancellation tests, compare scaling against the documented complexity, and verify language boundaries. Attach results and the human walkthrough for new or redesigned components.
- Before each milestone, review outstanding risks, repeat recovery drills appropriate to the impact and check that developers at different experience levels can use the documentation. Record actual participants and gaps.
- At major releases and annually, verify archived fixtures, migration paths, reproducible builds and toolchain availability. Track retirement plans for unsupported formats.

## Release decision

Require 100% of declared mandatory cases to pass on each advertised profile. Count skipped, flaky, missing and untested cases as unresolved. Publish totals and exclusions. Require zero unresolved critical or high-severity safety, security or data-loss defects. Block release on missing provenance, failed recovery, unsigned artifacts or unexplained dependency imports.

A complete pass establishes evidence for that matrix only. It cannot prove all future applications, machines or inputs will work. Keep a public defect list, versioned support policy and rollback instructions with each build.
