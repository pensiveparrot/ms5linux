# ms5linux requirements

Draft 0.3. These are proposed qualification targets. No minimum configuration or guest OS has been verified. [SPEC.md](SPEC.md) defines the full feature set. [TESTING.md](TESTING.md) defines milestone evidence.

## Machine profiles

- **M1 development guest** uses x86-64 UEFI, GPT, two vCPUs, 4 GiB RAM, 128 MiB video memory, SATA AHCI, PS/2 and an EFI framebuffer. Use a standalone VDI. Begin offline.
- **M2 installer** uses the same guest with an optical drive and a blank 64 GiB disk. Attach a separate control disk for preservation tests.
- **M6 physical desktop** targets a two-core x86-64 UEFI PC, 8 GiB RAM, 64 GiB system storage, supported AHCI or NVMe, 1280 × 720 display, keyboard and pointer. Qualify exact graphics, sound and network devices per model. Local installation and login must work offline.
- **VM host** targets four logical CPUs, 16 GiB RAM and hardware virtualization enabled with second-level address translation. Qualify Intel VMX/EPT and AMD SVM/NPT independently. Budget another 64 GiB of free storage for one reference guest plus space for installation media and copies. Check actual resources before each start.

Record peak memory, disk growth, boot time and interactive latency for each tested profile. Revise sizing from measured results. Hosting is optional on the hardware. The manager must ship on every desktop installation.

## OS acceptance

- **OS-01 · Build and boot (M0–M1).** Reproduce unsigned payloads on two clean hosts. Audit the first-party boundary. Boot a verified kernel, isolate user processes and retain a shell-created file after power-off.
- **OS-02 · Install and recover (M2).** Install from ISO offline, create a local account, switch package generations and recover from an interrupted update. Preserve unrelated disks and user files. Resolve the Nix scope in [R01](REMEDIATIONS.md) before claiming parity.
- **OS-03 · Local desktop (M3).** Log in offline, navigate the red and black shell by keyboard, adjust accessibility settings, edit and reopen a file, use the calculator and terminal, and launch the disk manager.
- **OS-04 · Workstation (M4).** Complete every bundled application workflow in SPEC section 5, NAS transfer, printing, backup and restore, and [MS5P](MS5P.md) delivery with Internet disconnected and a local link available. Report unavailable peers correctly.
- **OS-05 · Compatibility (M5).** Test native execution and each foreign application personality separately. Publish application versions, operations, failures and overhead. VM execution earns no application compatibility credit.
- **OS-06 · Release (M6).** Pass physical hardware, accessibility, migration, security review and recovery gates. Verify clean ISO and VDI artifacts on a second host. Publish limitations and reproducible evidence.

## Preinstalled Virtual Machine Manager

Build the application, disk engine, virtualization support, firmware and device models from scratch. VirtualBox is a workflow reference and external test host only. The first supported workload is installing ms5linux from its own ISO on a physical ms5linux host.

- **VM-01 · Offline availability (M3).** Open the manager from the launch menu without downloads, accounts or elevated desktop privileges. Explain missing host capabilities and keep disk operations available.
- **VM-02 · Disk images (M3).** Create fixed or dynamically allocated standalone VDI files, inspect capacity and occupied space, validate, clone and detach while stopped. Clones must be independent. Reject malformed images, unsupported variants, raw devices and simultaneous writers without changing data.
- **VM-03 · Machine creation (M4).** Name a VM, assign vCPUs and RAM, create or attach a disk, select a read-only boot ISO and review boot order. Persist settings across host reboots. Reject invalid allocations before launch and explain how to correct them.
- **VM-04 · Execution (M5).** Start, display, capture and release input, pause, resume, request shutdown and confirm forced power-off. Install offline, eject media and cold boot from disk. Verify a saved file survives.
- **VM-05 · Isolation and recovery (M5).** Start disconnected with no host folders, clipboard, device passthrough or raw disk access. Enforce owner permissions and resource limits. Report storage exhaustion and interrupted writes without silently resetting or replacing the disk.
- **VM-06 · Removal (M5).** Unregistering a stopped VM preserves its files. Deleting a disk requires separate confirmation showing its path and capacity. Block deletion while attached or referenced elsewhere. Never delete installation media.

M6 requires VM-01 through VM-06 on each advertised host profile. Additional guest operating systems, snapshots, saved memory, networking, GPU acceleration and nested virtualization require separate qualification.
