//! The radio makes its App and Link in place at the start (`new_at`: zeros, then the fields that don't start so); the
//! simulator and the tests take `new()`. Both are the same App, whatever was in the memory.
use rt880_app::{link::Link, App};
use std::mem::{size_of, MaybeUninit};
use std::ptr::addr_of;

// the whole value as a static has it: the bytes that mean nothing (a none's inside, the gaps) are zeros
static mut APP: App = App::new();
static mut LINK: Link = Link::new();

fn bytes<T>(p: *const T) -> Vec<u8> {
    // SAFETY: memory that was filled whole before; volatile, as some of it is only bytes and no value
    (0..size_of::<T>()).map(|i| unsafe { p.cast::<u8>().add(i).read_volatile() }).collect()
}

fn made_in_place<T>(name: &str, new: *const T, new_at: fn(&mut MaybeUninit<T>) -> &mut T) {
    let new = bytes(new);
    let made = [0xA5, 0x5A, 0xC3, 0x3C].map(|fill| {
        let mut at = Box::new(MaybeUninit::<T>::uninit());
        // SAFETY: the box's own memory
        unsafe { at.as_mut_ptr().write_bytes(fill, 1) };
        (fill, bytes(new_at(&mut at) as *const T))
    });
    for (_, m) in &made {
        let wrong: Vec<usize> = (0..new.len()).filter(|&i| new[i] != 0 && m[i] != new[i]).collect();
        assert!(wrong.is_empty(), "{name}: a field that doesn't start as zeros is missing from new_at's list, at {wrong:?}");
    }
    let left: Vec<usize> = (0..new.len()).filter(|&i| made.iter().all(|(fill, m)| m[i] == *fill)).collect();
    assert!(left.is_empty(), "{name}: still what was in the memory before, at {left:?}");
}

#[test]
fn app_made_in_place() {
    made_in_place("App", addr_of!(APP), App::new_at);
}

#[test]
fn link_made_in_place() {
    made_in_place("Link", addr_of!(LINK), Link::new_at);
}
