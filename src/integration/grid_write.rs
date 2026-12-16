use super::{observer::cell, pe_scan, picture, tile};

fn number(address: u64) -> Option<u32> {
    let mut bytes = [0; 4];
    pe_scan::read_memory(address as usize, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

struct Grid {
    list: u64,
    storage: u64,
    count: u32,
    length: u32,
}
impl Grid {
    fn read(home: u64, index: usize) -> Option<Self> {
        let grid = Self::current(home)?;
        let capacity = number(grid.storage + 0xC)?;
        (grid.count as usize == index && grid.count < capacity).then_some(grid)
    }

    fn current(home: u64) -> Option<Self> {
        let class = cell(home)?;
        if number(class + 0x18)? != 0x910D_6A0F {
            return None;
        }
        let list = cell(home + 0x30)?;
        let storage = cell(list + 8)?;
        let count = number(list + 0x10)?;
        let length = number(storage + 8)?;
        let capacity = number(storage + 0xC)?;
        (count <= length && length <= capacity && capacity <= 64).then_some(Self {
            list,
            storage,
            count,
            length,
        })
    }
    fn slot(&self, index: usize) -> u64 {
        self.storage + 0x28 + index as u64 * 8
    }
}

unsafe fn write<T>(address: u64, value: T) {
    unsafe { (address as *mut T).write_unaligned(value) }
}

pub unsafe fn append(
    image: usize,
    home: u64,
    placement: tile::TilePlacement,
) -> Result<usize, &'static str> {
    let index = placement.index;
    let grid = Grid::read(home, index).ok_or("grid changed")?;
    let wrapper = cell(grid.slot(index - 1)).ok_or("no stock wrapper")?;
    let wrapper_class = cell(wrapper).ok_or("no wrapper class")?;
    if number(wrapper_class + 0x6c).is_none_or(|flags| flags & 0x405c != 0) {
        return Err("wrapper cannot be allocated in nursery");
    }
    let item = cell(wrapper + 8).ok_or("no stock item")?;
    let item_class = cell(item).ok_or("no stock item class")?;
    unsafe {
        let lock: unsafe extern "system" fn(usize) = std::mem::transmute(image + 0x4B40);
        let unlock: unsafe extern "system" fn(usize) = std::mem::transmute(image + 0x04D9_DAB0);
        let notify: unsafe extern "system" fn(u64) = std::mem::transmute(image + 0x0151_7F10);
        let appended: unsafe extern "system" fn(u64) = std::mem::transmute(image + 0x044D_1310);
        let create: unsafe extern "system" fn(*mut u64, u64) =
            std::mem::transmute(image + 0x007C_D470);
        let store: unsafe extern "system" fn(u64, u32, u64) =
            std::mem::transmute(image + 0x03DF_DBB0);
        let lock_object = image + 0x0AAD_44E0;

        lock(lock_object);
        let icon = picture::register(image);
        unlock(lock_object);
        let icon = icon?;
        let mut new_wrapper = 0;
        create(&mut new_wrapper, wrapper_class);
        if new_wrapper == 0 {
            return Err("wrapper allocation failed");
        }
        let grid = Grid::read(home, index).ok_or("grid moved during wrapper allocation")?;
        store(grid.storage, grid.count, new_wrapper);
        write(grid.storage + 8, grid.length.max(grid.count + 1));

        let mut new_item = 0;
        create(&mut new_item, item_class);
        let grid = Grid::read(home, index).ok_or("grid moved during item allocation")?;
        let result = (|| {
            if new_item == 0 {
                return Err("item allocation failed");
            }
            let live_wrapper = cell(grid.slot(index))
                .filter(|ptr| *ptr != 0)
                .ok_or("wrapper lost")?;
            if cell(live_wrapper) != Some(wrapper_class) {
                return Err("parked wrapper class changed");
            }
            let changes = number(grid.list + 0x14).ok_or("missing change counter")?;
            // Reacquire the stock template after the VM allocations.
            let template = cell(grid.slot(index - 1)).ok_or("stock wrapper moved")?;
            if cell(template) != Some(wrapper_class) {
                return Err("stock wrapper class changed");
            }
            let template_item = cell(template + 8).ok_or("stock item moved")?;
            if cell(template_item) != Some(item_class) {
                return Err("stock item class changed");
            }
            let wrapper_word = cell(template + 0x10).ok_or("missing stock wrapper flags")?;
            let mut fields = [0; 0x20];
            if !pe_scan::read_memory(template_item as usize + 8, &mut fields) {
                return Err("stock tile fields unavailable");
            }
            fields[..4].copy_from_slice(&placement.app_id.to_le_bytes());
            fields[4..8].copy_from_slice(&picture::LABEL_HASH.to_le_bytes());
            fields[8..16].copy_from_slice(&icon.to_le_bytes());
            fields[0x10] = 0;
            fields[0x11] = 1;
            fields[0x12] = 0;
            write(new_item + 8, fields);
            write(live_wrapper + 8, new_item);
            write(live_wrapper + 16, wrapper_word);

            lock(lock_object);
            for offset in [8, 16, 24, 25, 12] {
                notify(new_item + offset);
            }
            write(grid.list + 0x10, grid.count + 1);
            write(grid.list + 0x14, changes.wrapping_add(1));
            appended(home + 0x30);
            unlock(lock_object);
            Ok(index)
        })();
        if result.is_err() {
            store(grid.storage, grid.count, 0);
            write(grid.storage + 8, grid.count);
        }
        result
    }
}
