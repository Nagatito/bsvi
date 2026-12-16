//! Grid placement and lifecycle rules, independent of the game VM.

pub const LABEL: &str = "Wallpapers";
pub const APP_ID: u32 = u32::from_be_bytes(*b"BSVI");
const MAX_GRID_CAPACITY: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub struct TilePlacement {
    pub index: usize,
    pub app_id: u32,
    pub label: &'static str,
}

pub fn plan_append(existing_ids: &[u32], capacity: usize) -> Option<TilePlacement> {
    if capacity > MAX_GRID_CAPACITY || existing_ids.len() >= capacity {
        return None;
    }
    (!existing_ids.contains(&APP_ID)).then_some(TilePlacement {
        index: existing_ids.len(),
        app_id: APP_ID,
        label: LABEL,
    })
}

/// Inspect a home object on the script thread, inside the grid fill window.
/// The reader must return false for any unreadable range.
pub fn inspect_grid(
    home_object: u64,
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
) -> Option<TilePlacement> {
    fn field<const N: usize>(
        read: &mut impl FnMut(u64, &mut [u8]) -> bool,
        base: u64,
        offset: u64,
    ) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        if base < 0x10000 || !read(base.checked_add(offset)?, &mut bytes) {
            return None;
        }
        Some(bytes)
    }

    let mut pointer = |base, offset| field(&mut read, base, offset).map(u64::from_le_bytes);
    let home_class = pointer(home_object, 0)?;
    let list = pointer(home_object, 0x30)?;
    let storage = pointer(list, 8)?;
    let home_type = u32::from_le_bytes(field(&mut read, home_class, 0x18)?);
    if home_type != 0x910D_6A0F {
        return None;
    }
    let count = u32::from_le_bytes(field(&mut read, list, 0x10)?) as usize;
    let length = u32::from_le_bytes(field(&mut read, storage, 8)?) as usize;
    let capacity = u32::from_le_bytes(field(&mut read, storage, 0xC)?) as usize;
    if count == 0 || count > length || length > capacity || capacity > MAX_GRID_CAPACITY {
        return None;
    }

    let mut ids = [0; MAX_GRID_CAPACITY];
    for (index, id) in ids[..count].iter_mut().enumerate() {
        let wrapper = u64::from_le_bytes(field(&mut read, storage, 0x28 + index as u64 * 8)?);
        let wrapper_class = u64::from_le_bytes(field(&mut read, wrapper, 0)?);
        if u32::from_le_bytes(field(&mut read, wrapper_class, 0x18)?) != 0x3300_F2B0 {
            return None;
        }
        let item = u64::from_le_bytes(field(&mut read, wrapper, 8)?);
        let item_class = u64::from_le_bytes(field(&mut read, item, 0)?);
        if u32::from_le_bytes(field(&mut read, item_class, 0x18)?) != 0x5E56_4F80 {
            return None;
        }
        *id = u32::from_le_bytes(field(&mut read, item, 8)?);
    }

    plan_append(&ids[..count], capacity)
}

#[cfg(test)]
#[derive(Debug, Default, PartialEq, Eq)]
pub enum TileState {
    #[default]
    Hidden,
    Idle,
    Focused,
    Open,
}

#[cfg(test)]
pub enum Event {
    Registered,
    Focus(u32),
    FocusLost(u32),
    Accept,
    Back,
    PhoneClosed,
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub enum Lifecycle {
    Selected,
    Opened,
    Closed,
}

#[cfg(test)]
impl TileState {
    pub fn handle(&mut self, event: Event) -> Option<Lifecycle> {
        use Event::*;
        use TileState::*;
        match (&*self, event) {
            (Hidden, Registered) => *self = Idle,
            (Idle, Focus(APP_ID)) => {
                *self = Focused;
                return Some(Lifecycle::Selected);
            }
            (Focused, FocusLost(APP_ID)) => *self = Idle,
            (Focused, Focus(id)) if id != APP_ID => *self = Idle,
            (Focused, Accept) => {
                *self = Open;
                return Some(Lifecycle::Opened);
            }
            (Open, Back) => {
                *self = Focused;
                return Some(Lifecycle::Closed);
            }
            (Open, PhoneClosed) => {
                *self = Hidden;
                return Some(Lifecycle::Closed);
            }
            (_, PhoneClosed) => *self = Hidden,
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_grid_requires_valid_classes_and_no_duplicate() {
        let base = 0x10000;
        let mut memory = [0; 0x800];
        for (offset, value) in [
            (0, base + 0x100),
            (0x30, base + 0x200),
            (0x208, base + 0x300),
            (0x328, base + 0x400),
            (0x400, base + 0x500),
            (0x408, base + 0x600),
            (0x600, base + 0x700),
        ] {
            memory[offset..offset + 8].copy_from_slice(&u64::to_le_bytes(value));
        }
        for (offset, value) in [
            (0x118, 0x910D_6A0F),
            (0x210, 1),
            (0x308, 1),
            (0x30C, 2),
            (0x518, 0x3300_F2B0),
            (0x718, 0x5E56_4F80),
            (0x608, 42),
        ] {
            memory[offset..offset + 4].copy_from_slice(&u32::to_le_bytes(value));
        }
        let inspect = |memory: &[u8]| {
            inspect_grid(base, |address, out| {
                let offset = (address - base) as usize;
                let Some(bytes) = memory.get(offset..offset + out.len()) else {
                    return false;
                };
                out.copy_from_slice(bytes);
                true
            })
        };
        assert_eq!(inspect(&memory).unwrap().index, 1);
        memory[0x608..0x60C].copy_from_slice(&APP_ID.to_le_bytes());
        assert_eq!(inspect(&memory), None);
        memory[0x608..0x60C].copy_from_slice(&42u32.to_le_bytes());
        memory[0x718..0x71C].fill(0);
        assert_eq!(inspect(&memory), None);
    }

    #[test]
    fn appends_only_when_spare_and_not_already_present() {
        assert_eq!(
            plan_append(&[10, 20], 3),
            Some(TilePlacement {
                index: 2,
                app_id: APP_ID,
                label: "Wallpapers"
            })
        );
        assert_eq!(plan_append(&[10, 20], 2), None);
        assert_eq!(plan_append(&[10, APP_ID], 3), None);
        assert_eq!(plan_append(&[10], 65), None);
    }

    #[test]
    fn lifecycle_ignores_stock_focus_and_closes_once() {
        let mut tile = TileState::default();
        assert_eq!(tile.handle(Event::Focus(APP_ID)), None);
        tile.handle(Event::Registered);
        tile.handle(Event::Focus(1));
        assert_eq!(tile.handle(Event::Accept), None);
        assert_eq!(tile.handle(Event::Focus(APP_ID)), Some(Lifecycle::Selected));
        assert_eq!(tile.handle(Event::Focus(APP_ID)), None);
        tile.handle(Event::FocusLost(APP_ID));
        assert_eq!(tile.handle(Event::Accept), None);
        tile.handle(Event::Focus(APP_ID));
        assert_eq!(tile.handle(Event::Accept), Some(Lifecycle::Opened));
        assert_eq!(tile.handle(Event::Accept), None);
        assert_eq!(tile.handle(Event::Back), Some(Lifecycle::Closed));
        assert_eq!(tile.handle(Event::Accept), Some(Lifecycle::Opened));
        assert_eq!(tile.handle(Event::PhoneClosed), Some(Lifecycle::Closed));
        assert_eq!(tile.handle(Event::PhoneClosed), None);
    }
}
