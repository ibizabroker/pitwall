use std::ffi::{CStr, CString, c_char, c_void};
use std::marker::PhantomData;

type CFTypeRef = *const c_void;
type CFIndex = isize;
type IoObject = u32;

const UTF8: u32 = 0x0800_0100;
const SINT64: CFIndex = 4;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringCreateWithCString(alloc: CFTypeRef, text: *const c_char, encoding: u32)
    -> CFTypeRef;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(
        text: CFTypeRef,
        buffer: *mut c_char,
        size: CFIndex,
        encoding: u32,
    ) -> bool;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: CFTypeRef, kind: CFIndex, value: *mut c_void) -> bool;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> bool;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: CFTypeRef) -> CFIndex;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFArrayGetCount(array: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: CFIndex) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(info: CFTypeRef) -> CFTypeRef;
    fn IOPSGetPowerSourceDescription(info: CFTypeRef, source: CFTypeRef) -> CFTypeRef;
    fn IOServiceMatching(name: *const c_char) -> CFTypeRef;
    fn IOServiceGetMatchingService(main_port: u32, matching: CFTypeRef) -> IoObject;
    fn IORegistryEntryFromPath(main_port: u32, path: *const c_char) -> IoObject;
    fn IORegistryEntryGetChildIterator(
        entry: IoObject,
        plane: *const c_char,
        iterator: *mut IoObject,
    ) -> i32;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFTypeRef,
        alloc: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOObjectRelease(object: IoObject) -> i32;
}

struct Owned(CFTypeRef);

impl Owned {
    fn new(cf: CFTypeRef) -> Option<Self> {
        (!cf.is_null()).then(|| Self(cf))
    }

    fn string(text: &str) -> Option<Self> {
        let text = CString::new(text).ok()?;
        Self::new(unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub(super) struct Entry(IoObject);

impl Entry {
    fn new(object: IoObject) -> Option<Self> {
        (object != 0).then(|| Self(object))
    }

    pub(super) fn matching_service(class: &CStr) -> Option<Self> {
        Self::new(unsafe { IOServiceGetMatchingService(0, IOServiceMatching(class.as_ptr())) })
    }

    pub(super) fn device_tree_children(path: &CStr) -> Vec<Self> {
        let Some(parent) = Self::new(unsafe { IORegistryEntryFromPath(0, path.as_ptr()) }) else {
            return Vec::new();
        };
        let mut iterator = 0;
        let status = unsafe {
            IORegistryEntryGetChildIterator(parent.0, c"IODeviceTree".as_ptr(), &mut iterator)
        };
        let Some(iterator) = Self::new(iterator).filter(|_| status == 0) else {
            return Vec::new();
        };
        std::iter::from_fn(|| Self::new(unsafe { IOIteratorNext(iterator.0) })).collect()
    }

    fn property(&self, key: &str) -> Option<Owned> {
        let key = Owned::string(key)?;
        Owned::new(unsafe { IORegistryEntryCreateCFProperty(self.0, key.0, std::ptr::null(), 0) })
    }

    pub(super) fn int(&self, key: &str) -> Option<i64> {
        number(self.property(key)?.0)
    }

    pub(super) fn bytes(&self, key: &str) -> Option<Vec<u8>> {
        data(self.property(key)?.0)
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

pub(super) struct Description<'info> {
    dict: CFTypeRef,
    _info: PhantomData<&'info Owned>,
}

impl Description<'_> {
    fn get(&self, key: &str) -> CFTypeRef {
        match Owned::string(key) {
            Some(key) => unsafe { CFDictionaryGetValue(self.dict, key.0) },
            None => std::ptr::null(),
        }
    }

    pub(super) fn int(&self, key: &str) -> Option<i64> {
        number(self.get(key))
    }

    pub(super) fn flag(&self, key: &str) -> Option<bool> {
        boolean(self.get(key))
    }

    pub(super) fn text(&self, key: &str) -> Option<String> {
        string(self.get(key))
    }
}

pub(super) fn find_power_source<T>(mut read: impl FnMut(&Description) -> Option<T>) -> Option<T> {
    let info = Owned::new(unsafe { IOPSCopyPowerSourcesInfo() })?;
    let list = Owned::new(unsafe { IOPSCopyPowerSourcesList(info.0) })?;
    let count = unsafe { CFArrayGetCount(list.0) };
    (0..count).find_map(|index| {
        let dict =
            unsafe { IOPSGetPowerSourceDescription(info.0, CFArrayGetValueAtIndex(list.0, index)) };
        (!dict.is_null())
            .then_some(Description {
                dict,
                _info: PhantomData,
            })
            .and_then(|source| read(&source))
    })
}

fn is(cf: CFTypeRef, type_id: usize) -> bool {
    !cf.is_null() && unsafe { CFGetTypeID(cf) } == type_id
}

fn number(cf: CFTypeRef) -> Option<i64> {
    if !is(cf, unsafe { CFNumberGetTypeID() }) {
        return None;
    }
    let mut value = 0i64;
    unsafe { CFNumberGetValue(cf, SINT64, (&raw mut value).cast()) }.then_some(value)
}

fn boolean(cf: CFTypeRef) -> Option<bool> {
    if !is(cf, unsafe { CFBooleanGetTypeID() }) {
        return None;
    }
    Some(unsafe { CFBooleanGetValue(cf) })
}

fn string(cf: CFTypeRef) -> Option<String> {
    if !is(cf, unsafe { CFStringGetTypeID() }) {
        return None;
    }
    let mut buffer = [0 as c_char; 64];
    let ok = unsafe { CFStringGetCString(cf, buffer.as_mut_ptr(), buffer.len() as CFIndex, UTF8) };
    if !ok {
        return None;
    }
    let text = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    Some(text.to_string_lossy().into_owned())
}

fn data(cf: CFTypeRef) -> Option<Vec<u8>> {
    if !is(cf, unsafe { CFDataGetTypeID() }) {
        return None;
    }
    let (len, bytes) = unsafe { (CFDataGetLength(cf), CFDataGetBytePtr(cf)) };
    let len = usize::try_from(len).ok()?;
    if len == 0 || bytes.is_null() {
        return Some(Vec::new());
    }
    Some(unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_property_that_an_entry_lacks_is_none() {
        let mac = Entry::matching_service(c"IOPlatformExpertDevice").unwrap();
        assert_eq!(mac.int("pitwall-no-such-property"), None);
        assert_eq!(mac.bytes("pitwall-no-such-property"), None);
        assert!(Entry::matching_service(c"PitwallNoSuchService").is_none());
    }
}
