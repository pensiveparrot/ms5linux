# ms5linux implementation tasks

All tasks are open. Follow [design.md](design.md) and [requirements.md](requirements.md). Close each item with a revision, reproducible test, result and known limitations. Apply [SPEC section 8](SPEC.md#8-engineering-requirements) to each component.

## M0 · Build foundation — OS-01

- [ ] Resolve the Nix boundary in R01, pin build tools and document the source and dependency audit.
- [ ] Define the x86-64 boot handoff, syscall ABI, source layout and serial test harness.
- [ ] Build the EFI image and standalone VDI writer. Compare unsigned payloads from two clean hosts.

## M1 · Persistent guest — OS-01

- [ ] Implement verified EFI boot, interrupts, memory protection, scheduler, user processes and shell.
- [ ] Bring up AHCI, durable filesystem writes and shutdown. Run the cold-boot marker and untouched-copy control from [R02](REMEDIATIONS.md).
- [ ] Publish the experimental VDI with exact VirtualBox settings and serial logs.

## M2 · Installation and recovery — OS-02

- [ ] Build the offline ISO, disk selector, partitioner, account setup and recovery entry.
- [ ] Implement store verification, profile changes, generation rollback and interrupted-install recovery.
- [ ] Test each write boundary and compare the unrelated control disk before and after installation.

## M3 · Desktop and disk images — OS-03, VM-01, VM-02

- [ ] Implement compositor, shell, theme, keyboard navigation, accessibility, settings and local application workflows.
- [ ] Extend the M0 writer with fixed and dynamic allocation, validation, locking, cloning and recovery. Test zero reads, corrupt maps, aliases and interrupted publication.
- [ ] Preinstall the manager and disk editor. Complete the offline disk suite on a host with virtualization disabled.

## M4 · Workstation and VM setup — OS-04, VM-03

- [ ] Complete browser, media, office, development tools, printers and backup workflows. Run NAS and MS5P suites with and without a usable link.
- [ ] Qualify physical storage, graphics, input, power and network devices. Complete independent review before sensitive use.
- [ ] Add the machine registry, resource checks, creation wizard, ISO attachment and persistent boot settings. Test cancellation and host restart.
- [ ] Prototype kernel VM handles, guest memory isolation and vCPU exits. Demonstrate serial output on each proposed CPU backend separately.

## M5 · Execution and compatibility — OS-05, VM-04 to VM-06

- [ ] Build guest firmware, virtual devices, restricted workers, console and lifecycle controls. Boot the M2 ISO and install to a fresh dynamic disk.
- [ ] Pass the host execution, recovery and removal suites in [TESTING.md](TESTING.md). Repeat with fixed storage.
- [ ] Implement and qualify Linux, Windows and macOS application paths separately. Record per-version gaps and overhead.

## M6 · Release qualification — OS-06, VM-01 to VM-06

- [ ] Repeat all mandatory workflows on each claimed profile. Publish measured hardware needs and unsupported combinations.
- [ ] Complete migration, restore, accessibility, long-running usage and independent security reviews including VM isolation.
- [ ] Verify signed ISO and VDI downloads on a second host. Publish manifests, test evidence and recovery instructions. Keep incomplete builds experimental.
