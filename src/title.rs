use std::sync::atomic::{AtomicUsize, Ordering};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
// Caller supplies an aligned slot in a live D3D12 COM method table.
pub unsafe fn swap_slot(slot: usize, to: usize) -> Option<usize> {
    let mut old = 0;
    unsafe {
        if VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut old) == 0 {
            return None;
        }
        let was = AtomicUsize::from_ptr(slot as *mut usize).swap(to, Ordering::AcqRel);
        VirtualProtect(slot as *const _, 8, old, &mut old);
        Some(was)
    }
}
