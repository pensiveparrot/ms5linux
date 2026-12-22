//! Read-only view of the CPU exposed to this kernel, possibly by another VM.
use core::arch::x86_64::{__cpuid, CpuidResult};

pub fn report(print: impl FnMut(&[u8])) {
    inspect(__cpuid, print);
}

fn inspect(mut query: impl FnMut(u32) -> CpuidResult, mut print: impl FnMut(&[u8])) {
    let vmx = query(0).eax >= 1 && query(1).ecx & (1 << 5) != 0;
    let extended = query(0x8000_0000).eax;
    let svm = extended >= 0x8000_0001 && query(0x8000_0001).ecx & (1 << 2) != 0;
    print(b"CPU features visible to ms5linux\r\n");
    if vmx {
        print(b"VMX exposed, EPT unchecked\r\n");
    } else {
        print(b"VMX not exposed\r\n");
    }
    if !svm {
        print(b"SVM not exposed\r\n");
    } else if extended < 0x8000_000a {
        print(b"SVM exposed, NPT unknown (missing CPUID leaf)\r\n");
    } else if query(0x8000_000a).edx & 1 != 0 {
        print(b"SVM exposed, NPT exposed\r\n");
    } else {
        print(b"SVM exposed, required NPT not exposed\r\n");
    }
    if !vmx && !svm {
        print(b"No virtualization extensions visible. Check firmware or nested VM settings.\r\n");
    }
    print(b"Firmware enablement unchecked. Offline VM plans available.\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(basic: u32, extended: u32, vmx: u32, svm: u32, npt: u32) -> String {
        let mut output = Vec::new();
        inspect(
            |leaf| {
                let mut r = CpuidResult { eax: 0, ebx: 0, ecx: 0, edx: 0 };
                match leaf {
                    0 => r.eax = basic,
                    1 if basic >= 1 => r.ecx = vmx,
                    0x8000_0000 => r.eax = extended,
                    0x8000_0001 if extended >= leaf => r.ecx = svm,
                    0x8000_000a if extended >= leaf && svm & 4 != 0 => r.edx = npt,
                    _ => panic!("unexpected CPUID leaf {leaf:x}"),
                }
                r
            },
            |line| output.extend_from_slice(line),
        );
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn hidden_or_missing_leaves() {
        for output in [sample(0, 0, 32, 4, 1), sample(1, 0x8000_000a, 16, 2, 1)] {
            assert!(output.contains("VMX not exposed\r\nSVM not exposed"));
            assert!(output.contains("Check firmware or nested VM settings"));
            assert!(output.contains("Offline VM plans available"));
        }
    }

    #[test]
    fn vmx_does_not_imply_ept() {
        let output = sample(1, 0, 32, 0, 0);
        assert!(output.contains("VMX exposed, EPT unchecked"));
        assert!(!output.contains("No virtualization"));
    }

    #[test]
    fn distinguish_unreported_missing_and_present_npt() {
        assert!(sample(1, 0x8000_0001, 0, 4, 1).contains("NPT unknown"));
        assert!(sample(1, 0x8000_000a, 0, 4, 2).contains("required NPT not exposed"));
        assert!(sample(1, 0x8000_000a, 0, 4, 1).contains("SVM exposed, NPT exposed"));
    }
}
