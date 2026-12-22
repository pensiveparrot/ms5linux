# ms5linux

A design for an independently written, Linux-compatible desktop operating system. The target is a daily driver with a red and black desktop, built-in productivity tools, compatibility with Linux, Windows and macOS applications, and peer communication during Internet outages.

Use `display large` for double-size console text and `display contrast` for white text on black. Restore the defaults with `display normal` and `display color`. Changing size clears the visible console. On a writable guest disk, use `display save` to keep both choices across reboots and `display load` to restore them. Save a keyboard preference separately with `layout save` or `layout save NAME`. Press F1 to return to US input.

Guest disk saves now verify all 16 data sectors and the snapshot header before reporting success. After a single-snapshot warning, [repair the damaged copy](BOOT.md#repair-a-damaged-snapshot) without changing files. Use `rollback` to preview a return to the previous guest file table. [Review the affected files](BOOT.md#roll-back-the-guest-file-table) before running `rollback confirm`.

**Experimental boot prototype.** [Build and test the VDI](BOOT.md) in disposable VirtualBox machines only. A first-party EFI loader enters a small kernel with its own page tables, a guarded stack, a local APIC timer, a ring-3 shell with a framebuffer console and PS/2 keyboard input and a persistent volume for 32 text files of up to 240 bytes each. Type directly in the VirtualBox window or connect through COM1. Use `display` for console dimensions. Select `layout uk`, `layout dvorak` or `layout us`. Press F1 to restore US input. To insert a euro sign, press F2, type 20AC and press Enter. [The console](BOOT.md#keyboard-layouts-and-display-checks) displays Latin-1, modern Hangul and modern Greek (F4 for Korean two-set input, F3 for Greek, F1 for US) and keeps supported accents with their letters during Backspace. Files retain the original UTF-8 bytes. Use `shutdown` to flush the disk and power off the tested VirtualBox guest. Use `apps` to list the disk programs. Try `calc 6 * 7`, `wc NAME` or `grep NAME TEXT`. Run `pair calc 6 * 7 | wc NAME` to launch two independent programs. A timer schedules the shell and up to four children with private address spaces. Run `irqs` to check keyboard and serial interrupts, input queue overflows and SATA command completions. Use `mem` to show the free 4 KiB frame count in hexadecimal. Run `probe` to test private memory and fault recovery. Try `pair vmem tls A | vmem tls B` to check thread-local storage across task switches. Use `run vmem` to check demand paging and copy-on-write from the shared zero page. [Add native programs](BOOT.md#adding-a-native-program) to a fresh VDI without rebuilding the kernel. There is no general program loader, general filesystem, installer, desktop or application compatibility yet.

**Guest MS5P inspector.** Use [`run ms5p NAME`](BOOT.md#inspect-an-ms5p-frame) to check one hex-encoded datagram or serial record in a text file. The native program reports frame type, fragment index and count, payload length, hops and lifetime. Networking and receipt authentication remain open.

**Build verification.** [Rebuild unsigned images in a clean directory](BOOT.md#pinned-clean-rebuild) and compare the tool versions, source hashes, link maps and generated files with another build. The verifier traces source and embedded files for all ten standard guest executables, recompiles each object and relinks it independently. Run `python tools/reproduce.py --local` after building.

**[Live ISO](BOOT.md#live-iso).** Boot build/ms5linux-x86_64.iso in a disposable EFI64 VirtualBox machine without a hard disk. Try the shell and five native programs offline. Files disappear on restart.

**[Experimental installer](BOOT.md#experimental-installer-iso).** A separate installer ISO writes a persistent guest to a new 64 GiB test VDI created with tools/prepare_target.py. Use disposable VirtualBox machines only. Check the target ID before confirming. Use the [recovery ISO](BOOT.md#recovery-iso) on a disposable clone to inspect either valid file generation in RAM. For a damaged installed disk, [restore a text snapshot to a new VDI](BOOT.md#offline-file-recovery). [Inspect an interrupted installation](BOOT.md#inspect-an-interrupted-installation) with `python tools/prepare_target.py --inspect build/target.vdi` before retrying. When the marker and existing plan data match, [resume on an independent clone](BOOT.md#resume-on-an-independent-clone) to preserve the interrupted source. This prototype supports a fixed partition layout and has no account setup or general recovery tools.

**Offline disk editor.** [Create, inspect, validate and clone standalone VDIs](BOOT.md#offline-disk-editor) on the development host using Python. Fixed and dynamic disks work without a running hypervisor. [Create or clone a managed disk](BOOT.md#standalone-managed-disks) without a VM and attach it later by UUID. [Read, write and recover individual sectors](BOOT.md#journaled-sector-writes) on a stopped test disk. The guest manager and desktop remain planned.

**[Shell executable layout](BOOT.md#user-tasks-and-prototype-abi-1).** The shell and scheduler test workers support up to 16 KiB of executable code. The current shell uses two pages. Catalog applications retain their existing one-page code limit.

**[Tab completion](BOOT.md#complete-a-name-with-tab).** Complete commands, installed program names, source filenames and saved VM plans. Ambiguous matches stop at their shared prefix. Press Enter to run the line.

**[Command editing](BOOT.md#edit-a-command-line).** Move with Left, Right, Home and End. Insert text or use Backspace and Delete on the guest keyboard or over COM1.

**[Shell history](BOOT.md#recall-shell-commands).** Use Up and Down on the guest keyboard or Ctrl-P and Ctrl-N over COM1 to recall and edit the last seven commands. Press Enter to run the displayed line.

**[Guest storage](BOOT.md#inspect-guest-storage).** Use `df` to check free file slots and append space, `du` to list text sizes and `stat NAME` to compare current and previous file lengths.

**[Shell pipelines](BOOT.md#sort-and-limit-guest-output).** Try `ls | sort | head -n 5` or combine files with `cat first second | sort -u`. Use `previous | sort` to inspect names in the prior snapshot.

**[Field selection and totals](BOOT.md#select-fields-and-calculate-totals).** Run `ls | xargs du | awk '{sum += $1} END {print sum}'` to total stored bytes or use `awk '{print $NF}'` to select each row's last field.

**[Read selected files](BOOT.md#read-files-selected-by-a-pipeline).** Try `ls | grep note | xargs du` to see matching file sizes or `cat names | xargs cat` to read the files in a saved list.

**[Pipeline substitution](BOOT.md#substitute-text-in-a-pipeline).** Preview a literal edit with `cat note | sed s/old/new/g`. Add `> note` to save it.

**[Pipeline filters](BOOT.md#match-extract-and-count-pipeline-rows).** Use `ls | grep log | wc -l` to count matching names or `cat first second | cut -f 1 | sort -u` to list distinct first fields.

**[Save pipeline output](BOOT.md#save-pipeline-output).** Try `ls | sort | paste -s -d , > names`. Use `>>` to append without adding a separator.

**[Extract text](BOOT.md#extract-characters-and-fields).** Use `cut note -c 1-5` for the first five Unicode code points or `cut note -f 2 -d ,` for the second comma-separated field.

**[Guest text editing](BOOT.md#find-and-replace-text-in-the-shell).** Search filenames and contents with `find TEXT`. Check a literal edit with `preview NAME /old/new/` and save it with `replace NAME /old/new/`.

**[Guest file recovery](BOOT.md#recover-a-file-in-the-shell).** Use `previous` to list files from the last snapshot, `previous NAME` to read one and `restore NAME DEST` to copy it to an unused name. Run `changes` to see what changed. On a full volume, `revert NAME` previews an in-place replacement and shows how to confirm. The next file change replaces this volume-wide history.

**[Selective file recovery](BOOT.md#recover-selected-older-files).** Compare saved generations with `python tools/rescue.py DISK.vdi --compare`. Use `--copy-file` to recover older versions alongside the latest files on a new VDI.

**[Offline system verification](BOOT.md#offline-system-verification).** Run `python tools/rescue.py DISK.vdi --verify-system` to compare the boot records, EFI partition and built-in programs with the local build after guest file changes.

**Guest VM plans.** Run [`vm caps`](BOOT.md#check-virtualization-features) to see which CPU virtualization features are visible to ms5linux. [Open a stopped VM handle](BOOT.md#open-a-stopped-vm-handle) with `vm open NAME`, inspect it with `vm handles` and release it with `vm close ID`. [Manage private pages](BOOT.md#manage-private-guest-pages) with `vm map`, `vm pages` and `vm unmap`. Each stopped handle supports up to 72 KiB of backed memory. Use the preinstalled `vm` shell command to preview, save and update machine plans on a persistent guest disk. Use [`vm budget 4 8192 65536`](BOOT.md#check-a-vm-resource-budget) to check saved plans against a chosen vCPU, RAM and disk budget. Use `vm fit 4 8192 65536` when 8192 MiB is available before host and video reserves. Append one or more plan names to check a group. Repeat [`--select NAME`](BOOT.md#compare-selected-plans-on-the-host) on the host to check the same group against available resources. Use `vm create Demo 1 1024 live 0` for a diskless plan and supply `--iso` on host import. Use `vm space` to total virtual capacity and estimated initial and maximum VDI file sizes. Run `vm plan` with an existing name to compare settings before `vm update`. After shutdown, run `python tools/machine.py guest-plans build/working.vdi` to check saved plans against host limits and available storage. Then [review and import the plan](BOOT.md#guest-vm-plans) on the development host to create a stopped profile. Choose a host name with `--host-name` and optionally reuse a matching detached VDI with `--disk-id` for fixed or dynamic plans. Use [`--iso` and `--boot-first`](BOOT.md#select-a-boot-iso-during-import) to review a host-selected read-only ISO and boot order during import. Running the VM still requires an external hypervisor.

**[Check registered VMs together](BOOT.md#check-registered-machines-together).** Run `python tools/machine.py check-group Work Lab` to verify media, preview boot choices and compare combined CPU, RAM and disk growth with available host resources.

**Machine profiles.** [Create and review stopped machines](BOOT.md#offline-machine-profiles) with persistent CPU, RAM, disk, read-only ISO and boot settings. The host-side CLI keeps [firmware test variables](BOOT.md#profile-firmware-variables) separate for each machine. It checks resources and media and supports [one-time disk or ISO boot selection](BOOT.md#one-time-boot-selection) during creation, import and later configuration. Its [installation and recovery presets](BOOT.md#installation-and-recovery-presets) prepare a new installer target or an independent recovery clone. The [disk inventory](BOOT.md#managed-disk-inventory-and-removal) keeps manager-created disks available after unregistering and supports separate confirmed removal on Windows. [Inspect host allocation and estimate dynamic clone size](BOOT.md#managed-disk-space) with `disk-space DISK_UUID --scan`. [Recover an interrupted editor write](BOOT.md#recover-an-interrupted-managed-disk-write) by disk UUID after reviewing its pending sector. [Interrupted profile changes](BOOT.md#interrupted-profile-changes) reconcile on the next manager command. For interruptions before the first creation record, [review and copy an unregistered stage](BOOT.md#copy-an-unregistered-staged-disk) into a detached VDI. A verified staged disk can be reattached by UUID. Deletion is never replayed. Native execution remains open.

- [OS requirements](requirements.md) list proposed hardware profiles and acceptance criteria.
- [System design](design.md) explains boot, storage, application execution and the preinstalled Virtual Machine Manager.
- [Implementation tasks](tasks.md) break the work into milestones M0 through M6.
- [Limitations and remediation plan](REMEDIATIONS.md) tracks open decisions, practical fallbacks and evidence needed for each milestone.
- [Implementation specification](SPEC.md) covers the kernel, applications, package management, installer and release plan.
- [MS5P framing prototype](MS5P.md#framing-prototype) includes a Rust library and Python reference. Run `python tools/test_ms5p.py` on the host. Test [offline custody](MS5P.md#offline-custody-simulation), [replay after deletion](MS5P.md#replay-after-deletion), [per-origin rate limits](MS5P.md#per-origin-admission-rates), fragment recovery, retry scheduling and the shared offline switch with `python tools/test_ms5p_store.py -v`. Run `python tools/test_ms5p_routes.py -v` for [simulated route selection](MS5P.md#simulated-route-selection). Guest networking remains open.
- [Verification and VirtualBox plan](TESTING.md) defines the evidence required to ship and how to test future images.

The full M1 target is an x86-64 UEFI guest that boots from a VDI, opens a shell and preserves a file across a cold restart. The desktop and application compatibility milestones follow separately.
