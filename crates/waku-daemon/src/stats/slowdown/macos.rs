//! Read kernel counters in-process so diagnosing process contention never
//! has to acquire a subprocess permit or wait for a shell.
use core_foundation::{
    base::{CFAllocatorRef, CFType, CFTypeRef, TCFType},
    dictionary::{CFDictionary, CFMutableDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use serde::Serialize;
use std::ptr;

pub(super) fn pressure() -> Option<i32> {
    let mut level = 0i32;
    let mut size = size_of_val(&level);
    // SAFETY: read-only sysctl with a sized integer destination.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&raw mut level).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    (result == 0 && size == size_of_val(&level)).then_some(level)
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const libc::c_char) -> CFMutableDictionaryRef;
    fn IOServiceGetMatchingServices(
        port: u32,
        matching: CFMutableDictionaryRef,
        iter: *mut u32,
    ) -> i32;
    fn IOIteratorNext(iter: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
}

/// Cumulative across attached block storage drivers. Adjacent samples give
/// throughput and total service time per operation without naming any device.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DiskCounters {
    drivers: u32,
    read_bytes: u64,
    written_bytes: u64,
    reads: u64,
    writes: u64,
    read_ns: u64,
    write_ns: u64,
}

pub(super) fn disk_counters() -> Option<DiskCounters> {
    let mut totals = DiskCounters::default();
    let mut iter = 0;
    let key = CFString::new("Statistics");
    // SAFETY: matching consumes the dictionary. Each successful iterator and
    // entry owns one send right, released below. The copied CF property is
    // independently owned and type-checked before looking up any numbers.
    unsafe {
        let matching = IOServiceMatching(c"IOBlockStorageDriver".as_ptr());
        if matching.is_null() || IOServiceGetMatchingServices(0, matching, &mut iter) != 0 {
            return None;
        }
        loop {
            let entry = IOIteratorNext(iter);
            if entry == 0 {
                break;
            }
            let raw =
                IORegistryEntryCreateCFProperty(entry, key.as_concrete_TypeRef(), ptr::null(), 0);
            IOObjectRelease(entry);
            if raw.is_null() {
                continue;
            }
            let property = CFType::wrap_under_create_rule(raw);
            let Some(stats) = property.downcast::<CFDictionary>() else {
                continue;
            };
            let number = |name: &str| -> Option<u64> {
                let name = CFString::new(name);
                let value = stats.find(name.as_CFTypeRef())?;
                CFType::wrap_under_get_rule(*value)
                    .downcast::<CFNumber>()?
                    .to_i64()?
                    .try_into()
                    .ok()
            };
            let [
                Some(read),
                Some(written),
                Some(reads),
                Some(writes),
                Some(read_ns),
                Some(write_ns),
            ] = [
                "Bytes (Read)",
                "Bytes (Write)",
                "Operations (Read)",
                "Operations (Write)",
                "Total Time (Read)",
                "Total Time (Write)",
            ]
            .map(number)
            else {
                continue;
            };
            totals.drivers += 1;
            totals.read_bytes += read;
            totals.written_bytes += written;
            totals.reads += reads;
            totals.writes += writes;
            totals.read_ns += read_ns;
            totals.write_ns += write_ns;
        }
        IOObjectRelease(iter);
    }
    (totals.drivers > 0).then_some(totals)
}
