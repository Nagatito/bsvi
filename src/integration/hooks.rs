use std::ffi::c_void;

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const PAGE_GUARD: u32 = 0x100;
const PAGE_NOACCESS: u32 = 0x01;
const NEAR_STEP: usize = 0x10000;
const NEAR_LIMIT: usize = 0x7000_0000;
const ABSOLUTE_JUMP_SIZE: usize = 14;

#[derive(Clone, Copy)]
pub struct HookSpec {
    pub name: &'static str,
    pub rva: usize,
    pub expected: &'static [u8],
    pub stolen: usize,
    pub replacement: usize,
}

struct PreparedHook {
    name: &'static str,
    target: usize,
    relay: usize,
    trampoline: usize,
    allocation: usize,
    original: Vec<u8>,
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
    fn VirtualAlloc(
        address: *mut c_void,
        size: usize,
        allocation_type: u32,
        protect: u32,
    ) -> *mut c_void;
    fn VirtualProtect(address: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn VirtualQuery(
        address: *const c_void,
        info: *mut MemoryBasicInformation,
        size: usize,
    ) -> usize;
    fn ReadProcessMemory(
        process: isize,
        address: *const c_void,
        buffer: *mut c_void,
        size: usize,
        read: *mut usize,
    ) -> i32;
    fn FlushInstructionCache(process: isize, address: *const c_void, size: usize) -> i32;
}

#[cfg(windows)]
pub fn install_many(
    image_base: usize,
    specs: &[HookSpec],
    publish: impl FnOnce(&[usize]),
) -> Result<Vec<usize>, String> {
    if specs.is_empty() {
        return Err("no detours requested".into());
    }

    let mut prepared = Vec::with_capacity(specs.len());
    for spec in specs {
        if !(5..=16).contains(&spec.stolen) || spec.expected.len() < 8 || spec.rva % 8 != 0 {
            return Err(format!("{} has an invalid prologue length", spec.name));
        }
        if spec.expected.len() < spec.stolen {
            return Err(format!(
                "{} signature is shorter than its detour",
                spec.name
            ));
        }
        let target = image_base
            .checked_add(spec.rva)
            .ok_or_else(|| format!("{} address overflow", spec.name))?;
        let mut actual = vec![0u8; spec.expected.len()];
        if !read_memory(target, &mut actual) || actual != spec.expected {
            return Err(format!(
                "{} signature changed; no hooks installed",
                spec.name
            ));
        }
        let mut original = vec![0u8; spec.stolen];
        if !read_memory(target, &mut original) {
            return Err(format!("{} prologue is unreadable", spec.name));
        }
        let allocation = allocate_near(target)
            .ok_or_else(|| format!("could not allocate a near relay for {}", spec.name))?;
        let relay = allocation;
        let trampoline = allocation + 32;
        let mut trampoline_bytes = Vec::with_capacity(spec.stolen + ABSOLUTE_JUMP_SIZE);
        trampoline_bytes.extend_from_slice(&original);
        append_absolute_jump(&mut trampoline_bytes, target + spec.stolen);
        let mut relay_bytes = Vec::with_capacity(ABSOLUTE_JUMP_SIZE);
        append_absolute_jump(&mut relay_bytes, spec.replacement);
        // SAFETY: this page was allocated writable for our process and both
        // generated code buffers fit inside its first 4 KiB.
        unsafe {
            std::ptr::copy_nonoverlapping(
                relay_bytes.as_ptr(),
                relay as *mut u8,
                relay_bytes.len(),
            );
            std::ptr::copy_nonoverlapping(
                trampoline_bytes.as_ptr(),
                trampoline as *mut u8,
                trampoline_bytes.len(),
            );
        }
        prepared.push(PreparedHook {
            name: spec.name,
            target,
            relay,
            trampoline,
            allocation,
            original,
        });
    }

    // Mark generated code executable before changing any game instruction.
    for hook in &prepared {
        let mut previous = 0;
        // SAFETY: allocation is a page returned by VirtualAlloc and contains
        // only the relay and trampoline generated above.
        let ok = unsafe {
            VirtualProtect(
                hook.allocation as *mut c_void,
                0x1000,
                PAGE_EXECUTE_READ,
                &mut previous,
            )
        };
        if ok == 0 {
            return Err(format!(
                "could not protect generated code for {}",
                hook.name
            ));
        }
        flush(hook.allocation, 0x1000);
    }

    let originals: Vec<_> = prepared.iter().map(|hook| hook.trampoline).collect();
    publish(&originals);
    let mut patched = 0usize;
    for hook in &prepared {
        if let Err(error) = patch_target(hook) {
            for prior in prepared[..=patched].iter().rev() {
                let _ = restore_target(prior);
            }
            return Err(error);
        }
        patched += 1;
    }

    Ok(originals)
}

#[cfg(not(windows))]
pub fn install_many(
    _image_base: usize,
    _specs: &[HookSpec],
    _publish: impl FnOnce(&[usize]),
) -> Result<Vec<usize>, String> {
    Err("phone detours are available only on Windows".into())
}

#[cfg(windows)]
fn read_memory(address: usize, destination: &mut [u8]) -> bool {
    let mut info = MemoryBasicInformation::default();
    // SAFETY: VirtualQuery writes the x64 memory information structure.
    let queried = unsafe {
        VirtualQuery(
            address as *const c_void,
            &mut info,
            std::mem::size_of::<MemoryBasicInformation>(),
        )
    };
    if queried != std::mem::size_of::<MemoryBasicInformation>()
        || info.state != MEM_COMMIT
        || info.protect & (PAGE_GUARD | PAGE_NOACCESS) != 0
    {
        return false;
    }
    let start = info.base_address as usize;
    let Some(end) = start.checked_add(info.region_size) else {
        return false;
    };
    let Some(read_end) = address.checked_add(destination.len()) else {
        return false;
    };
    if address < start || read_end > end {
        return false;
    }
    let mut bytes_read = 0usize;
    // SAFETY: ReadProcessMemory validates the in-process read and bounds the
    // write to the destination slice length.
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

#[cfg(windows)]
fn allocate_near(target: usize) -> Option<usize> {
    let aligned = target & !(NEAR_STEP - 1);
    let mut distance = NEAR_STEP;
    while distance <= NEAR_LIMIT {
        for candidate in [aligned.checked_sub(distance), aligned.checked_add(distance)] {
            let Some(candidate) = candidate else { continue };
            if !fits_rel32(target + 5, candidate) {
                continue;
            }
            // SAFETY: a null result simply means this exact address is in use.
            let memory = unsafe {
                VirtualAlloc(
                    candidate as *mut c_void,
                    0x1000,
                    MEM_RESERVE | MEM_COMMIT,
                    PAGE_EXECUTE_READWRITE,
                )
            };
            if !memory.is_null() {
                return Some(memory as usize);
            }
        }
        distance = distance.checked_add(NEAR_STEP)?;
    }
    None
}

fn fits_rel32(from_after_instruction: usize, destination: usize) -> bool {
    let displacement = destination as i128 - from_after_instruction as i128;
    (i32::MIN as i128..=i32::MAX as i128).contains(&displacement)
}

fn append_absolute_jump(code: &mut Vec<u8>, destination: usize) {
    code.extend_from_slice(&[0xFF, 0x25, 0x00, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&(destination as u64).to_le_bytes());
}

#[cfg(windows)]
fn patch_target(hook: &PreparedHook) -> Result<(), String> {
    let displacement = (hook.relay as i128) - (hook.target as i128 + 5);
    let Ok(displacement) = i32::try_from(displacement) else {
        return Err(format!("{} relay is outside rel32 range", hook.name));
    };
    let mut patch = vec![0x90u8; 5];
    patch[0] = 0xE9;
    patch[1..5].copy_from_slice(&displacement.to_le_bytes());
    write_executable(hook.target, &patch).map_err(|_| format!("{} code patch failed", hook.name))
}

#[cfg(windows)]
fn restore_target(hook: &PreparedHook) -> Result<(), ()> {
    write_executable(hook.target, &hook.original[..5])
}

#[cfg(windows)]
fn write_executable(address: usize, bytes: &[u8]) -> Result<(), ()> {
    let mut previous = 0u32;
    // SAFETY: this changes protection on the validated game code span only.
    if unsafe {
        VirtualProtect(
            address as *mut c_void,
            bytes.len(),
            PAGE_EXECUTE_READWRITE,
            &mut previous,
        )
    } == 0
    {
        return Err(());
    }
    // SAFETY: VirtualProtect made the requested range writable.
    unsafe {
        use std::sync::atomic::{AtomicU64, Ordering};
        let entry = &*(address as *const AtomicU64);
        let mut word = entry.load(Ordering::Acquire).to_le_bytes();
        word[..bytes.len()].copy_from_slice(bytes);
        entry.store(u64::from_le_bytes(word), Ordering::SeqCst);
    };
    flush(address, bytes.len());

    let mut ignored = 0u32;
    // SAFETY: restore exactly the protection returned by the prior call.
    if unsafe { VirtualProtect(address as *mut c_void, bytes.len(), previous, &mut ignored) } == 0 {
        return Err(());
    }
    Ok(())
}

#[cfg(windows)]
fn flush(address: usize, size: usize) {
    // SAFETY: the current process handle pseudo-value and generated span are valid.
    unsafe { FlushInstructionCache(-1, address as *const c_void, size) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel32_range_is_checked_without_wrapping() {
        assert!(fits_rel32(0x1000, 0x2000));
        assert!(!fits_rel32(0x1000, 0x9000_0000_00));
    }

    #[test]
    fn absolute_jump_is_fourteen_bytes_and_preserves_target() {
        let mut bytes = Vec::new();
        append_absolute_jump(&mut bytes, 0x1234_5678_9ABC_DEF0);
        assert_eq!(&bytes[..6], &[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(
            u64::from_le_bytes(bytes[6..14].try_into().unwrap()),
            0x1234_5678_9ABC_DEF0
        );
    }
}
