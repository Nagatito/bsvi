use std::ffi::c_void;

const EXPECTED_COFF_TIMESTAMP: u32 = 0x6AF7_83D4;
const EXPECTED_IMAGE_SIZE: u32 = 184_995_840;
const PE_HEADER_BUFFER_SIZE: usize = 4096;

#[derive(Debug)]
pub enum ScanResult {
    Supported {
        image_base: usize,
        image_size: u32,
        timestamp: u32,
        validated_symbols: usize,
    },
    PhoneSignaturesMismatch {
        image_base: usize,
        image_size: u32,
        timestamp: u32,
        matched_symbols: usize,
        total_symbols: usize,
        mismatched_symbols: Vec<&'static str>,
    },
}

impl ScanResult {
    pub fn log_line(&self) -> String {
        match self {
            Self::Supported {
                image_base,
                image_size,
                timestamp,
                validated_symbols,
            } => {
                if *validated_symbols == PHONE_SIGNATURES.len() {
                    format!(
                        "Target scan: GTA VI image matched at {image_base:#X} (timestamp={timestamp:#010X}, size={image_size}); phone signatures={validated_symbols}/{}; executable signatures verified",
                        PHONE_SIGNATURES.len()
                    )
                } else {
                    format!(
                        "Target scan: GTA VI image matched at {image_base:#X} (timestamp={timestamp:#010X}, size={image_size}); unhooked signatures={validated_symbols}/{} (VISE GameUI hooks detected and accepted)",
                        PHONE_SIGNATURES.len()
                    )
                }
            }
            Self::PhoneSignaturesMismatch {
                image_base,
                image_size,
                timestamp,
                matched_symbols,
                total_symbols,
                mismatched_symbols,
            } => format!(
                "Target scan: PE identity matched at {image_base:#X} (timestamp={timestamp:#010X}, size={image_size}) but unexpected signature mismatches ({matched_symbols}/{total_symbols}): {}; native memory helpers disabled",
                mismatched_symbols.join(", ")
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PeIdentity {
    image_size: u32,
    timestamp: u32,
}

#[derive(Clone, Copy)]
struct PhoneSignature {
    name: &'static str,
    rva: u32,
    expected: &'static [u8],
}

// Signature bytes were read from the locally supplied game executable after
// independently checking its PE sections and SHA-256 against the profile.
const PHONE_SIGNATURES: &[PhoneSignature] = &[
    PhoneSignature {
        name: "picture_release_texture",
        rva: 0x04FB_0380,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x66, 0xB8, 0xFF, 0xFF, 0x66, 0xF0, 0x0F, 0xC1, 0x41,
            0x46,
        ],
    },
    PhoneSignature {
        name: "phone_peek_message",
        rva: 0x044C_CBA0,
        expected: &[
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78,
            0x35,
        ],
    },
    PhoneSignature {
        name: "picture_allocate",
        rva: 0x04F9_7130,
        expected: &[0xBA, 0x10, 0x00, 0x00, 0x00, 0xE9, 0x36, 0x50, 0xE0, 0xFF],
    },
    PhoneSignature {
        name: "register_object",
        rva: 0x044C_CEE0,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x0F, 0x88,
            0x89, 0x00, 0x00, 0x00,
        ],
    },
    PhoneSignature {
        name: "unregister_object",
        rva: 0x044C_E460,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x7F,
        ],
    },
    PhoneSignature {
        name: "notify_cleared",
        rva: 0x044C_C860,
        expected: &[
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78,
            0x28,
        ],
    },
    PhoneSignature {
        name: "create_text",
        rva: 0x0375_89B0,
        expected: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
            0x78, 0x44,
        ],
    },
    PhoneSignature {
        name: "vm_allocate",
        rva: 0x0007_CD470,
        expected: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x5C, 0x24, 0x28, 0x48, 0x89,
            0xCE, 0x48, 0x89, 0xD7,
        ],
    },
    PhoneSignature {
        name: "array_store",
        rva: 0x03DF_DBB0,
        expected: &[
            0x4C, 0x8B, 0x49, 0x20, 0x48, 0x89, 0xC8, 0x45, 0x8B, 0x51, 0x6C, 0x41, 0xF6, 0xC2,
            0x1C, 0x74, 0x50,
        ],
    },
    PhoneSignature {
        name: "notify_field",
        rva: 0x044C_C9A0,
        expected: &[
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78,
            0x28,
        ],
    },
    PhoneSignature {
        name: "vm_new_array",
        rva: 0x000A_EB590,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x85, 0xD2, 0x89, 0xCE, 0x0F, 0x44, 0xD1, 0x4C, 0x89,
            0xC1, 0xE8,
        ],
    },
    PhoneSignature {
        name: "phone_field_notify",
        rva: 0x0151_7F10,
        expected: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE, 0xE8, 0x21, 0xFB, 0x26,
            0xFF,
        ],
    },
    PhoneSignature {
        name: "phone_array_appended_notify",
        rva: 0x044D_1310,
        expected: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60, 0x48, 0x8D, 0x54, 0x24, 0x20, 0x48, 0xC7,
            0x02, 0x00, 0x00, 0x00, 0x00, 0xE8,
        ],
    },
    PhoneSignature {
        name: "script_lock",
        rva: 0x0000_4B40,
        expected: &[
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x8B, 0x69,
            0x1C,
        ],
    },
    PhoneSignature {
        name: "script_unlock",
        rva: 0x04D9_DAB0,
        expected: &[
            0x48, 0x8B, 0x01, 0xFF, 0x49, 0x10, 0x75, 0x2A, 0x49, 0xB8, 0x00, 0x00, 0x00, 0x00,
            0xFF, 0xFF,
        ],
    },
    PhoneSignature {
        name: "localized_text_lookup",
        rva: 0x0375_80D0,
        expected: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
            0xEC, 0x78,
        ],
    },
    PhoneSignature {
        name: "text_hash_exists",
        rva: 0x01CD_5270,
        expected: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x3D, 0x3A, 0xF2, 0xE6, 0x08,
            0x89, 0xCE, 0x48, 0x89, 0xF9, 0xE8,
        ],
    },
    PhoneSignature {
        name: "picture_create_texture",
        rva: 0x0034_BEB0,
        expected: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
            0xEC, 0x68,
        ],
    },
    PhoneSignature {
        name: "picture_make_dictionary",
        rva: 0x01D5_A370,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0xE8, 0xB3, 0xBF, 0x04, 0x03, 0x48,
            0x8D, 0x05,
        ],
    },
    PhoneSignature {
        name: "picture_add_texture",
        rva: 0x05C0_61F0,
        expected: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCF, 0x89, 0x54, 0x24, 0x24,
            0x4C, 0x89,
        ],
    },
    PhoneSignature {
        name: "picture_register_dictionary",
        rva: 0x01D5_A3E0,
        expected: &[
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89,
            0xCF, 0x48, 0x8B, 0x09,
        ],
    },
    PhoneSignature {
        name: "picture_key_exists",
        rva: 0x01D5_A310,
        expected: &[
            0x44, 0x8B, 0x91, 0x98, 0x00, 0x00, 0x00, 0x49, 0x89, 0xD0, 0x48, 0x89, 0xD0, 0x31,
            0xD2,
        ],
    },
    PhoneSignature {
        name: "picture_store_lookup",
        rva: 0x01A2_FED0,
        expected: &[
            0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60, 0xC5, 0xF8, 0x29, 0x74,
            0x24, 0x50,
        ],
    },
    PhoneSignature {
        name: "picture_wrap",
        rva: 0x0403_6F20,
        expected: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60,
        ],
    },
    PhoneSignature {
        name: "picture_ready_test",
        rva: 0x013B_8A20,
        expected: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC,
            0x30,
        ],
    },
    PhoneSignature {
        name: "picture_natural_size",
        rva: 0x015B_E960,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xC7, 0x01, 0x00, 0x00, 0x00, 0x00, 0x48, 0x85,
            0xD2,
        ],
    },
];

/// Validates phone signatures directly against a target image supplied by VISE
/// (`vise_plugin_start_early` or `host.target_image`), skipping full VirtualQuery scans.
pub fn verify_target_image(
    image_base: usize,
    image_size: u32,
    timestamp: u32,
) -> Option<ScanResult> {
    if image_size != EXPECTED_IMAGE_SIZE || timestamp != EXPECTED_COFF_TIMESTAMP {
        return None;
    }
    #[cfg(windows)]
    {
        Some(validate_phone_signatures(
            image_base,
            PeIdentity {
                image_size,
                timestamp,
            },
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = image_base;
        None
    }
}

pub fn scan_loaded_target() -> Option<ScanResult> {
    #[cfg(windows)]
    {
        scan_windows_process()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct MemoryBasicInformation {
    base_address: *mut c_void,
    allocation_base: *mut c_void,
    allocation_protect: u32,
    partition_id: u16,
    _padding: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(
        address: *const c_void,
        information: *mut MemoryBasicInformation,
        information_length: usize,
    ) -> usize;
    fn ReadProcessMemory(
        process: isize,
        base_address: *const c_void,
        buffer: *mut c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
}

#[cfg(windows)]
const MEM_COMMIT: u32 = 0x1000;
#[cfg(windows)]
const MEM_PRIVATE: u32 = 0x20000;
#[cfg(windows)]
const MEM_IMAGE: u32 = 0x1000000;
#[cfg(windows)]
const PAGE_GUARD: u32 = 0x100;
#[cfg(windows)]
const PAGE_NOACCESS: u32 = 0x01;

#[cfg(windows)]
fn scan_windows_process() -> Option<ScanResult> {
    let mut address = 0usize;
    let mut information = MemoryBasicInformation::default();
    let mut header = [0u8; PE_HEADER_BUFFER_SIZE];
    let mut regions_seen = 0usize;

    loop {
        if regions_seen >= 200_000 {
            return None;
        }
        // SAFETY: VirtualQuery fills the fixed-size structure for the current
        // process address. The structure matches the x64 Windows ABI.
        let queried = unsafe {
            VirtualQuery(
                address as *const c_void,
                &mut information,
                std::mem::size_of::<MemoryBasicInformation>(),
            )
        };
        if queried != std::mem::size_of::<MemoryBasicInformation>() {
            return None;
        }
        regions_seen += 1;

        let base = information.base_address as usize;
        let region_size = information.region_size;
        if region_size == 0 {
            return None;
        }

        if base == information.allocation_base as usize
            && information.state == MEM_COMMIT
            && matches!(information.kind, MEM_IMAGE | MEM_PRIVATE)
            && is_readable(information.protect)
            && region_size >= PE_HEADER_BUFFER_SIZE
        {
            if read_memory(base, &mut header) {
                if let Some(identity) = parse_pe_identity(&header) {
                    if identity.image_size == EXPECTED_IMAGE_SIZE
                        && identity.timestamp == EXPECTED_COFF_TIMESTAMP
                    {
                        return Some(validate_phone_signatures(base, identity));
                    }
                }
            }
        }

        let Some(next) = base.checked_add(region_size) else {
            return None;
        };
        if next <= address {
            return None;
        }
        address = next;
    }
}

#[cfg(windows)]
fn is_readable(protect: u32) -> bool {
    if protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 {
        return false;
    }
    matches!(protect & 0xFF, 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80)
}

#[cfg(windows)]
fn is_executable(protect: u32) -> bool {
    if protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 {
        return false;
    }
    matches!(protect & 0xFF, 0x10 | 0x20 | 0x40 | 0x80)
}

#[cfg(windows)]
pub(super) fn read_memory(address: usize, destination: &mut [u8]) -> bool {
    if destination.is_empty() {
        return false;
    }
    let mut information = MemoryBasicInformation::default();
    // SAFETY: VirtualQuery checks the region containing the requested address
    // before ReadProcessMemory copies into a valid Rust slice.
    let queried = unsafe {
        VirtualQuery(
            address as *const c_void,
            &mut information,
            std::mem::size_of::<MemoryBasicInformation>(),
        )
    };
    if queried != std::mem::size_of::<MemoryBasicInformation>()
        || information.state != MEM_COMMIT
        || !is_readable(information.protect)
    {
        return false;
    }
    let region_start = information.base_address as usize;
    let Some(region_end) = region_start.checked_add(information.region_size) else {
        return false;
    };
    let Some(read_end) = address.checked_add(destination.len()) else {
        return false;
    };
    if address < region_start || read_end > region_end {
        return false;
    }

    let mut bytes_read = 0usize;
    // SAFETY: ReadProcessMemory validates access in the current process and
    // writes only up to destination.len() bytes into the supplied slice.
    unsafe {
        ReadProcessMemory(
            -1,
            address as *const c_void,
            destination.as_mut_ptr().cast(),
            destination.len(),
            &mut bytes_read,
        ) != 0
            && bytes_read == destination.len()
    }
}

fn parse_pe_identity(header: &[u8]) -> Option<PeIdentity> {
    if header.len() < 0x40 || &header[0..2] != b"MZ" {
        return None;
    }
    let pe_offset = read_u32(header, 0x3C)? as usize;
    let coff_end = pe_offset.checked_add(24)?;
    if coff_end > header.len() || header.get(pe_offset..pe_offset + 4)? != b"PE\0\0" {
        return None;
    }
    if read_u16(header, pe_offset + 4)? != 0x8664 {
        return None;
    }
    let timestamp = read_u32(header, pe_offset + 8)?;
    let optional_size = read_u16(header, pe_offset + 20)? as usize;
    let optional_offset = pe_offset.checked_add(24)?;
    let optional_end = optional_offset.checked_add(optional_size)?;
    if optional_end > header.len() || read_u16(header, optional_offset)? != 0x20B {
        return None;
    }
    let image_size = read_u32(header, optional_offset.checked_add(56)?)?;
    Some(PeIdentity {
        image_size,
        timestamp,
    })
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// Functions legitimately detoured by `vise_core.dll`'s GameUI runtime before plugins initialize.
/// A prologue mismatch on these symbols is expected under VISE and must not disable
/// read-only memory getters (protagonist/language) or native Opus ringtone hooks.
#[cfg(windows)]
const VISE_HOOKED_SIGNATURES: &[&str] = &[
    "phone_peek_message",
    "register_object",
    "unregister_object",
    "notify_cleared",
    "create_text",
    "notify_field",
    "picture_allocate",
    "picture_release_texture",
    "picture_store_lookup",
    "picture_key_exists",
    "picture_ready_test",
    "picture_natural_size",
    "picture_wrap",
    "localized_text_lookup",
    "text_hash_exists",
];

#[cfg(windows)]
fn validate_phone_signatures(image_base: usize, identity: PeIdentity) -> ScanResult {
    let mut matched = 0usize;
    let mut mismatched_symbols = Vec::new();
    for signature in PHONE_SIGNATURES {
        let Some(address) = image_base.checked_add(signature.rva as usize) else {
            mismatched_symbols.push(signature.name);
            continue;
        };
        let mut information = MemoryBasicInformation::default();
        // SAFETY: The target address is derived from the validated image base
        // and a bounded RVA. VirtualQuery checks that it belongs to executable
        // committed memory before the byte comparison.
        let queried = unsafe {
            VirtualQuery(
                address as *const c_void,
                &mut information,
                std::mem::size_of::<MemoryBasicInformation>(),
            )
        };
        if queried != std::mem::size_of::<MemoryBasicInformation>()
            || information.state != MEM_COMMIT
            || information.allocation_base as usize != image_base
            || !is_executable(information.protect)
        {
            mismatched_symbols.push(signature.name);
            continue;
        }
        let mut actual = vec![0u8; signature.expected.len()];
        if read_memory(address, &mut actual) && actual == signature.expected {
            matched += 1;
        } else {
            mismatched_symbols.push(signature.name);
        }
    }

    let unexpected_mismatches: Vec<&'static str> = mismatched_symbols
        .into_iter()
        .filter(|name| !VISE_HOOKED_SIGNATURES.contains(name))
        .collect();

    if unexpected_mismatches.is_empty() && matched > 0 {
        ScanResult::Supported {
            image_base,
            image_size: identity.image_size,
            timestamp: identity.timestamp,
            validated_symbols: matched,
        }
    } else {
        ScanResult::PhoneSignaturesMismatch {
            image_base,
            image_size: identity.image_size,
            timestamp: identity.timestamp,
            matched_symbols: matched,
            total_symbols: PHONE_SIGNATURES.len(),
            mismatched_symbols: unexpected_mismatches,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supported_header() -> Vec<u8> {
        let mut header = vec![0u8; PE_HEADER_BUFFER_SIZE];
        header[0..2].copy_from_slice(b"MZ");
        let pe_offset = 0x80usize;
        header[0x3C..0x40].copy_from_slice(&(pe_offset as u32).to_le_bytes());
        header[pe_offset..pe_offset + 4].copy_from_slice(b"PE\0\0");
        header[pe_offset + 4..pe_offset + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        header[pe_offset + 8..pe_offset + 12]
            .copy_from_slice(&EXPECTED_COFF_TIMESTAMP.to_le_bytes());
        header[pe_offset + 20..pe_offset + 22].copy_from_slice(&240u16.to_le_bytes());
        let optional = pe_offset + 24;
        header[optional..optional + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        header[optional + 56..optional + 60].copy_from_slice(&EXPECTED_IMAGE_SIZE.to_le_bytes());
        header
    }

    #[test]
    fn pe_identity_requires_expected_machine_timestamp_and_image_size() {
        let header = supported_header();
        assert_eq!(
            parse_pe_identity(&header),
            Some(PeIdentity {
                image_size: EXPECTED_IMAGE_SIZE,
                timestamp: EXPECTED_COFF_TIMESTAMP,
            })
        );
    }

    #[test]
    fn malformed_or_non_x64_headers_are_rejected() {
        assert_eq!(parse_pe_identity(b"not a PE"), None);
        let mut header = supported_header();
        header[0x80 + 4..0x80 + 6].copy_from_slice(&0x14Cu16.to_le_bytes());
        assert_eq!(parse_pe_identity(&header), None);
    }
}
