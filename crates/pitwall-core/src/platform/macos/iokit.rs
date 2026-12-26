use std::ffi::{CStr, CString, c_char, c_void};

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
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: CFTypeRef, kind: CFIndex, value: *mut c_void) -> bool;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: CFTypeRef) -> CFIndex;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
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
