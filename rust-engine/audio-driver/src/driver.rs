//! The AudioServerPlugIn interface (CoreAudio/AudioServerPlugIn.h), implemented by hand: no bindings crate, only
//! the handful of C types and functions it needs.
#![allow(non_snake_case, non_upper_case_globals, clippy::missing_safety_doc)]

use crate::core::{Clock, Ring, CHANNELS, RING_FRAMES, SAMPLE_RATE};
use std::ffi::{c_char, c_void, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

type OSStatus = i32;
type HRESULT = i32;
type ObjectId = u32;
type CFTypeRef = *const c_void;

// ---------------------------------------------------------------------------------------------------------------
// C types

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CFUUIDBytes([u8; 16]);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PropertyAddress { selector: u32, scope: u32, element: u32 }

#[repr(C)]
#[derive(Clone, Copy)]
struct Asbd { sample_rate: f64, format_id: u32, format_flags: u32, bytes_per_packet: u32, frames_per_packet: u32,
              bytes_per_frame: u32, channels_per_frame: u32, bits_per_channel: u32, reserved: u32 }

#[repr(C)]
#[derive(Clone, Copy)]
struct ValueRange { min: f64, max: f64 }

#[repr(C)]
#[derive(Clone, Copy)]
struct RangedAsbd { format: Asbd, range: ValueRange }

#[repr(C)]
#[derive(Clone, Copy)]
struct SmpteTime { subframes: i16, subframe_divisor: i16, counter: u32, kind: u32, flags: u32,
                   hours: i16, minutes: i16, seconds: i16, frames: i16 }

#[repr(C)]
#[derive(Clone, Copy)]
struct TimeStamp { sample_time: f64, host_time: u64, rate_scalar: f64, word_clock_time: u64, smpte: SmpteTime,
                   flags: u32, reserved: u32 }

#[repr(C)]
pub struct IoCycleInfo { counter: u64, nominal_frames: u32, current_time: TimeStamp, input_time: TimeStamp,
                         output_time: TimeStamp, main_host_time: u64, device_host_time: u64 }

#[repr(C)]
struct MachTimebase { numer: u32, denom: u32 }

type Driver = *mut *const Interface;

/// AudioServerPlugInDriverInterface: the vtable, in header order.
#[repr(C)]
pub struct Interface {
    reserved: *const c_void,
    query_interface: unsafe extern "C" fn(*mut c_void, CFUUIDBytes, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "C" fn(*mut c_void) -> u32,
    release: unsafe extern "C" fn(*mut c_void) -> u32,
    initialize: unsafe extern "C" fn(Driver, *const c_void) -> OSStatus,
    create_device: unsafe extern "C" fn(Driver, CFTypeRef, *const c_void, *mut ObjectId) -> OSStatus,
    destroy_device: unsafe extern "C" fn(Driver, ObjectId) -> OSStatus,
    add_device_client: unsafe extern "C" fn(Driver, ObjectId, *const c_void) -> OSStatus,
    remove_device_client: unsafe extern "C" fn(Driver, ObjectId, *const c_void) -> OSStatus,
    perform_config_change: unsafe extern "C" fn(Driver, ObjectId, u64, *mut c_void) -> OSStatus,
    abort_config_change: unsafe extern "C" fn(Driver, ObjectId, u64, *mut c_void) -> OSStatus,
    has_property: unsafe extern "C" fn(Driver, ObjectId, i32, *const PropertyAddress) -> u8,
    is_property_settable: unsafe extern "C" fn(Driver, ObjectId, i32, *const PropertyAddress, *mut u8) -> OSStatus,
    get_property_data_size: unsafe extern "C" fn(Driver, ObjectId, i32, *const PropertyAddress, u32, *const c_void, *mut u32) -> OSStatus,
    get_property_data: unsafe extern "C" fn(Driver, ObjectId, i32, *const PropertyAddress, u32, *const c_void, u32, *mut u32, *mut c_void) -> OSStatus,
    set_property_data: unsafe extern "C" fn(Driver, ObjectId, i32, *const PropertyAddress, u32, *const c_void, u32, *const c_void) -> OSStatus,
    start_io: unsafe extern "C" fn(Driver, ObjectId, u32) -> OSStatus,
    stop_io: unsafe extern "C" fn(Driver, ObjectId, u32) -> OSStatus,
    get_zero_time_stamp: unsafe extern "C" fn(Driver, ObjectId, u32, *mut f64, *mut u64, *mut u64) -> OSStatus,
    will_do_io_operation: unsafe extern "C" fn(Driver, ObjectId, u32, u32, *mut u8, *mut u8) -> OSStatus,
    begin_io_operation: unsafe extern "C" fn(Driver, ObjectId, u32, u32, u32, *const IoCycleInfo) -> OSStatus,
    do_io_operation: unsafe extern "C" fn(Driver, ObjectId, ObjectId, u32, u32, u32, *const IoCycleInfo, *mut c_void, *mut c_void) -> OSStatus,
    end_io_operation: unsafe extern "C" fn(Driver, ObjectId, u32, u32, u32, *const IoCycleInfo) -> OSStatus,
}
unsafe impl Sync for Interface {}

#[cfg_attr(target_os = "macos", link(name = "CoreFoundation", kind = "framework"))]
extern "C" {
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> CFTypeRef;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFUUIDGetConstantUUIDWithBytes(alloc: *const c_void, b0: u8, b1: u8, b2: u8, b3: u8, b4: u8, b5: u8, b6: u8, b7: u8,
                                      b8: u8, b9: u8, b10: u8, b11: u8, b12: u8, b13: u8, b14: u8, b15: u8) -> CFTypeRef;
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
}
extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut MachTimebase) -> i32;
}

// ---------------------------------------------------------------------------------------------------------------
// Constants

const fn fc(s: &[u8; 4]) -> u32 { u32::from_be_bytes(*s) }

const NO_ERR: OSStatus = 0;
const E_NOINTERFACE: HRESULT = 0x8000_0004u32 as i32;
const ERR_BAD_OBJECT: OSStatus = fc(b"!obj") as i32;
const ERR_UNKNOWN_PROPERTY: OSStatus = fc(b"who?") as i32;
const ERR_BAD_SIZE: OSStatus = fc(b"!siz") as i32;
const ERR_UNSUPPORTED: OSStatus = fc(b"unop") as i32;
const ERR_UNSPECIFIED: OSStatus = fc(b"what") as i32;
const ERR_FORMAT: OSStatus = fc(b"!dat") as i32;

const UTF8: u32 = 0x0800_0100;

const IUNKNOWN: CFUUIDBytes = CFUUIDBytes([0, 0, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
/// kAudioServerPlugInDriverInterfaceUUID EEA5773D-CC43-49F1-8E00-8F96E7D23B17
const DRIVER_INTERFACE: CFUUIDBytes =
    CFUUIDBytes([0xEE, 0xA5, 0x77, 0x3D, 0xCC, 0x43, 0x49, 0xF1, 0x8E, 0x00, 0x8F, 0x96, 0xE7, 0xD2, 0x3B, 0x17]);
/// kAudioServerPlugInTypeUUID 443ABAB8-E7B3-491A-B985-BEB9187030DB
const PLUGIN_TYPE: [u8; 16] = [0x44, 0x3A, 0xBA, 0xB8, 0xE7, 0xB3, 0x49, 0x1A, 0xB9, 0x85, 0xBE, 0xB9, 0x18, 0x70, 0x30, 0xDB];

// Objects
const PLUGIN: ObjectId = 1;
struct DeviceInfo { id: ObjectId, input: ObjectId, output: ObjectId, name: &'static str, uid: &'static str }
const DEVICES: [DeviceInfo; 2] = [
    DeviceInfo { id: 2, input: 3, output: 4, name: "BierWave RX", uid: "io.github.oliversheley.bierwave.audio.rx" },
    DeviceInfo { id: 5, input: 6, output: 7, name: "BierWave TX", uid: "io.github.oliversheley.bierwave.audio.tx" },
];
const MANUFACTURER: &str = "BierWave";
const MODEL_UID: &str = "io.github.oliversheley.bierwave.audio.loopback";

// Scopes and classes
const INPUT: u32 = fc(b"inpt");
const OUTPUT: u32 = fc(b"outp");
const CLASS_OBJECT: u32 = fc(b"aobj");
const CLASS_PLUGIN: u32 = fc(b"aplg");
const CLASS_DEVICE: u32 = fc(b"adev");
const CLASS_STREAM: u32 = fc(b"astr");

// IO operations
const OP_READ_INPUT: u32 = fc(b"read");
const OP_WRITE_MIX: u32 = fc(b"rite");

const FORMAT: Asbd = Asbd {
    sample_rate: SAMPLE_RATE, format_id: fc(b"lpcm"), format_flags: 1 | 8, // float, packed (native endian)
    bytes_per_packet: 4 * CHANNELS as u32, frames_per_packet: 1, bytes_per_frame: 4 * CHANNELS as u32,
    channels_per_frame: CHANNELS as u32, bits_per_channel: 32, reserved: 0,
};

// ---------------------------------------------------------------------------------------------------------------
// State

struct Device { ring: Ring, clock: Clock, clients: u32 }
struct State { devices: [Mutex<Device>; 2] }

fn ticks_per_second() -> f64 {
    let mut tb = MachTimebase { numer: 1, denom: 1 };
    unsafe { mach_timebase_info(&mut tb) };
    1e9 * f64::from(tb.denom) / f64::from(tb.numer.max(1))
}

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(|| {
        let tps = ticks_per_second();
        let dev = || Mutex::new(Device { ring: Ring::new(), clock: Clock::new(tps), clients: 0 });
        State { devices: [dev(), dev()] }
    })
}

fn device_index(id: ObjectId) -> Option<usize> { DEVICES.iter().position(|d| d.id == id) }
fn stream_owner(id: ObjectId) -> Option<(usize, bool)> {
    DEVICES.iter().position(|d| d.input == id).map(|i| (i, true)).or_else(|| DEVICES.iter().position(|d| d.output == id).map(|i| (i, false)))
}
fn lock(i: usize) -> std::sync::MutexGuard<'static, Device> {
    state().devices[i].lock().unwrap_or_else(|e| e.into_inner())
}

static REFS: AtomicU32 = AtomicU32::new(0);

static INTERFACE: Interface = Interface {
    reserved: std::ptr::null(),
    query_interface, add_ref, release, initialize, create_device, destroy_device, add_device_client, remove_device_client,
    perform_config_change, abort_config_change, has_property, is_property_settable, get_property_data_size,
    get_property_data, set_property_data, start_io, stop_io, get_zero_time_stamp, will_do_io_operation,
    begin_io_operation, do_io_operation, end_io_operation,
};
#[allow(dead_code)] // read by coreaudiod through the pointer
struct DriverRef(*const Interface);
unsafe impl Sync for DriverRef {}
static mut DRIVER_REF: DriverRef = DriverRef(&INTERFACE);
fn driver_ref() -> *mut c_void { std::ptr::addr_of_mut!(DRIVER_REF) as *mut c_void }

/// Run an entry point; a panic becomes an error instead of taking coreaudiod down.
fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T { catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback) }

// ---------------------------------------------------------------------------------------------------------------
// Factory and IUnknown

/// Named in Info.plist (CFPlugInFactories). Called by coreaudiod to create the driver.
#[no_mangle]
pub unsafe extern "C" fn BierWave_Create(_alloc: *const c_void, requested_type: CFTypeRef) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let b = PLUGIN_TYPE;
        let want = CFUUIDGetConstantUUIDWithBytes(std::ptr::null(), b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10],
                                                  b[11], b[12], b[13], b[14], b[15]);
        if requested_type.is_null() || CFEqual(requested_type, want) == 0 { return std::ptr::null_mut(); }
        let _ = state();
        driver_ref()
    })
}

unsafe extern "C" fn query_interface(driver: *mut c_void, uuid: CFUUIDBytes, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() { return E_NOINTERFACE; }
    if driver != driver_ref() { *out = std::ptr::null_mut(); return E_NOINTERFACE; }
    if uuid == IUNKNOWN || uuid == DRIVER_INTERFACE {
        REFS.fetch_add(1, Ordering::Relaxed);
        *out = driver_ref();
        0
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}
unsafe extern "C" fn add_ref(_d: *mut c_void) -> u32 { REFS.fetch_add(1, Ordering::Relaxed) + 1 }
unsafe extern "C" fn release(_d: *mut c_void) -> u32 {
    // The driver is static and lives as long as coreaudiod; just keep the count honest.
    let r = REFS.load(Ordering::Relaxed);
    if r > 0 { REFS.store(r - 1, Ordering::Relaxed); r - 1 } else { 0 }
}

// ---------------------------------------------------------------------------------------------------------------
// Basic operations

unsafe extern "C" fn initialize(_d: Driver, _host: *const c_void) -> OSStatus { NO_ERR }
unsafe extern "C" fn create_device(_d: Driver, _desc: CFTypeRef, _client: *const c_void, _out: *mut ObjectId) -> OSStatus { ERR_UNSUPPORTED }
unsafe extern "C" fn destroy_device(_d: Driver, _id: ObjectId) -> OSStatus { ERR_UNSUPPORTED }
unsafe extern "C" fn add_device_client(_d: Driver, id: ObjectId, _c: *const c_void) -> OSStatus {
    if device_index(id).is_some() { NO_ERR } else { ERR_BAD_OBJECT }
}
unsafe extern "C" fn remove_device_client(_d: Driver, id: ObjectId, _c: *const c_void) -> OSStatus {
    if device_index(id).is_some() { NO_ERR } else { ERR_BAD_OBJECT }
}
unsafe extern "C" fn perform_config_change(_d: Driver, _id: ObjectId, _a: u64, _i: *mut c_void) -> OSStatus { NO_ERR }
unsafe extern "C" fn abort_config_change(_d: Driver, _id: ObjectId, _a: u64, _i: *mut c_void) -> OSStatus { NO_ERR }

// ---------------------------------------------------------------------------------------------------------------
// Properties

enum Value {
    U32(u32),
    F64(f64),
    Str(&'static str),
    Ids(Vec<ObjectId>),
    Rates(Vec<ValueRange>),
    Format(Asbd),
    Formats(Vec<RangedAsbd>),
    /// kAudioPlugInPropertyTranslateUIDToDevice: the answer depends on the qualifier.
    UidToDevice,
}

/// What an object answers for a property, or None if it doesn't have it.
fn property(obj: ObjectId, a: &PropertyAddress) -> Option<Value> {
    use Value::*;
    let sel = |s: &[u8; 4]| a.selector == fc(s);
    if obj == PLUGIN {
        let all: Vec<ObjectId> = DEVICES.iter().map(|d| d.id).collect();
        return match () {
            _ if sel(b"bcls") => Some(U32(CLASS_OBJECT)),
            _ if sel(b"clas") => Some(U32(CLASS_PLUGIN)),
            _ if sel(b"stdv") => Some(U32(0)),
            _ if sel(b"lmak") => Some(Str(MANUFACTURER)),
            _ if sel(b"ownd") || sel(b"dev#") => Some(Ids(all)),
            _ if sel(b"box#") || sel(b"clk#") => Some(Ids(Vec::new())),
            _ if sel(b"uidd") => Some(UidToDevice),
            _ if sel(b"rsrc") => Some(Str("")),
            _ => None,
        };
    }
    if let Some(i) = device_index(obj) {
        let d = &DEVICES[i];
        let streams = match a.scope { INPUT => vec![d.input], OUTPUT => vec![d.output], _ => vec![d.input, d.output] };
        return match () {
            _ if sel(b"bcls") => Some(U32(CLASS_OBJECT)),
            _ if sel(b"clas") => Some(U32(CLASS_DEVICE)),
            _ if sel(b"stdv") => Some(U32(PLUGIN)),
            _ if sel(b"lnam") => Some(Str(d.name)),
            _ if sel(b"lmak") => Some(Str(MANUFACTURER)),
            _ if sel(b"ownd") || sel(b"stm#") => Some(Ids(streams)),
            _ if sel(b"uid ") => Some(Str(d.uid)),
            _ if sel(b"muid") => Some(Str(MODEL_UID)),
            _ if sel(b"tran") => Some(U32(fc(b"virt"))),
            _ if sel(b"akin") => Some(Ids(vec![d.id])),
            _ if sel(b"clkd") => Some(U32(0)),
            _ if sel(b"livn") => Some(U32(1)),
            _ if sel(b"goin") => Some(U32(u32::from(lock(i).clients > 0))),
            // Never eligible as the Mac's default or alert device: macOS could otherwise move everyday sound (Chrome,
            // music) onto a loopback nobody hears, e.g. when AirPods reconnect. Programs still pick these by name or UID.
            _ if sel(b"dflt") || sel(b"sflt") => Some(U32(0)),
            _ if sel(b"ltnc") || sel(b"saft") => Some(U32(0)),
            _ if sel(b"ctrl") => Some(Ids(Vec::new())),
            _ if sel(b"nsrt") => Some(F64(SAMPLE_RATE)),
            _ if sel(b"nsr#") => Some(Rates(vec![ValueRange { min: SAMPLE_RATE, max: SAMPLE_RATE }])),
            _ if sel(b"hidn") => Some(U32(0)),
            _ if sel(b"dch2") => Some(Ids(vec![1, 2])),
            _ if sel(b"ring") => Some(U32(RING_FRAMES as u32)),
            _ => None,
        };
    }
    if let Some((i, input)) = stream_owner(obj) {
        let ranged = RangedAsbd { format: FORMAT, range: ValueRange { min: SAMPLE_RATE, max: SAMPLE_RATE } };
        return match () {
            _ if sel(b"bcls") => Some(U32(CLASS_OBJECT)),
            _ if sel(b"clas") => Some(U32(CLASS_STREAM)),
            _ if sel(b"stdv") => Some(U32(DEVICES[i].id)),
            _ if sel(b"ownd") => Some(Ids(Vec::new())),
            _ if sel(b"sact") => Some(U32(1)),
            _ if sel(b"sdir") => Some(U32(u32::from(input))),
            _ if sel(b"term") => Some(U32(if input { fc(b"line") } else { fc(b"spkr") })),
            _ if sel(b"schn") => Some(U32(1)),
            _ if sel(b"ltnc") => Some(U32(0)),
            _ if sel(b"sfmt") || sel(b"pft ") => Some(Format(FORMAT)),
            _ if sel(b"sfma") || sel(b"pfta") => Some(Formats(vec![ranged])),
            _ => None,
        };
    }
    None
}

fn known_object(obj: ObjectId) -> bool { obj == PLUGIN || device_index(obj).is_some() || stream_owner(obj).is_some() }

fn size_of(v: &Value) -> u32 {
    use std::mem::size_of as s;
    (match v {
        Value::U32(_) => s::<u32>(),
        Value::F64(_) => s::<f64>(),
        Value::Str(_) => s::<CFTypeRef>(),
        Value::Ids(l) => l.len() * s::<u32>(),
        Value::Rates(l) => l.len() * s::<ValueRange>(),
        Value::Format(_) => s::<Asbd>(),
        Value::Formats(l) => l.len() * s::<RangedAsbd>(),
        Value::UidToDevice => s::<ObjectId>(),
    }) as u32
}

unsafe fn put_one<T: Copy>(v: T, in_size: u32, out_size: *mut u32, out: *mut c_void) -> OSStatus {
    if (in_size as usize) < std::mem::size_of::<T>() || out.is_null() { return ERR_BAD_SIZE; }
    std::ptr::write_unaligned(out as *mut T, v);
    *out_size = std::mem::size_of::<T>() as u32;
    NO_ERR
}
/// Lists: as many items as fit, as Core Audio expects.
unsafe fn put_list<T: Copy>(v: &[T], in_size: u32, out_size: *mut u32, out: *mut c_void) -> OSStatus {
    let n = v.len().min(in_size as usize / std::mem::size_of::<T>());
    if n > 0 && out.is_null() { return ERR_BAD_SIZE; }
    for (k, item) in v.iter().take(n).enumerate() { std::ptr::write_unaligned((out as *mut T).add(k), *item); }
    *out_size = (n * std::mem::size_of::<T>()) as u32;
    NO_ERR
}
fn cf_string(s: &str) -> CFTypeRef {
    let c = CString::new(s).unwrap_or_default();
    unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) } // +1: the caller releases it
}
unsafe fn uid_to_device(q_size: u32, q: *const c_void) -> ObjectId {
    if (q_size as usize) < std::mem::size_of::<CFTypeRef>() || q.is_null() { return 0; }
    let s = std::ptr::read_unaligned(q as *const CFTypeRef);
    if s.is_null() { return 0; }
    let mut buf = [0 as c_char; 256];
    if CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0 { return 0; }
    let uid = std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy();
    DEVICES.iter().find(|d| d.uid == uid).map_or(0, |d| d.id)
}

unsafe extern "C" fn has_property(_d: Driver, obj: ObjectId, _pid: i32, addr: *const PropertyAddress) -> u8 {
    guard(0, || if addr.is_null() { 0 } else { u8::from(property(obj, &*addr).is_some()) })
}
unsafe extern "C" fn is_property_settable(_d: Driver, obj: ObjectId, _pid: i32, addr: *const PropertyAddress, out: *mut u8) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        if addr.is_null() || out.is_null() { return ERR_UNSPECIFIED; }
        if !known_object(obj) { return ERR_BAD_OBJECT; }
        if property(obj, &*addr).is_none() { return ERR_UNKNOWN_PROPERTY; }
        *out = 0; // one fixed format: nothing to set
        NO_ERR
    })
}
unsafe extern "C" fn get_property_data_size(_d: Driver, obj: ObjectId, _pid: i32, addr: *const PropertyAddress, _qs: u32,
                                            _q: *const c_void, out: *mut u32) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        if addr.is_null() || out.is_null() { return ERR_UNSPECIFIED; }
        if !known_object(obj) { return ERR_BAD_OBJECT; }
        match property(obj, &*addr) { Some(v) => { *out = size_of(&v); NO_ERR }, None => ERR_UNKNOWN_PROPERTY }
    })
}
unsafe extern "C" fn get_property_data(_d: Driver, obj: ObjectId, _pid: i32, addr: *const PropertyAddress, qs: u32, q: *const c_void,
                                       in_size: u32, out_size: *mut u32, out: *mut c_void) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        if addr.is_null() || out_size.is_null() { return ERR_UNSPECIFIED; }
        if !known_object(obj) { return ERR_BAD_OBJECT; }
        let Some(v) = property(obj, &*addr) else { return ERR_UNKNOWN_PROPERTY };
        match v {
            Value::U32(x) => put_one(x, in_size, out_size, out),
            Value::F64(x) => put_one(x, in_size, out_size, out),
            Value::Str(s) => {
                if (in_size as usize) < std::mem::size_of::<CFTypeRef>() || out.is_null() { return ERR_BAD_SIZE; }
                put_one(cf_string(s), in_size, out_size, out)
            },
            Value::Ids(l) => put_list(&l, in_size, out_size, out),
            Value::Rates(l) => put_list(&l, in_size, out_size, out),
            Value::Format(f) => put_one(f, in_size, out_size, out),
            Value::Formats(l) => put_list(&l, in_size, out_size, out),
            Value::UidToDevice => put_one(uid_to_device(qs, q), in_size, out_size, out),
        }
    })
}
unsafe extern "C" fn set_property_data(_d: Driver, obj: ObjectId, _pid: i32, addr: *const PropertyAddress, _qs: u32, _q: *const c_void,
                                       in_size: u32, data: *const c_void) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        if addr.is_null() { return ERR_UNSPECIFIED; }
        if !known_object(obj) { return ERR_BAD_OBJECT; }
        let a = &*addr;
        // Programs sometimes "set" the format or rate they just read. Accept exactly ours; refuse anything else.
        if device_index(obj).is_some() && a.selector == fc(b"nsrt") {
            if (in_size as usize) < 8 || data.is_null() { return ERR_BAD_SIZE; }
            return if std::ptr::read_unaligned(data as *const f64) == SAMPLE_RATE { NO_ERR } else { ERR_FORMAT };
        }
        if stream_owner(obj).is_some() && (a.selector == fc(b"sfmt") || a.selector == fc(b"pft ")) {
            if (in_size as usize) < std::mem::size_of::<Asbd>() || data.is_null() { return ERR_BAD_SIZE; }
            let f = std::ptr::read_unaligned(data as *const Asbd);
            let same = f.sample_rate == FORMAT.sample_rate && f.format_id == FORMAT.format_id && f.channels_per_frame == FORMAT.channels_per_frame
                && f.bits_per_channel == FORMAT.bits_per_channel && f.format_flags & 1 != 0;
            return if same { NO_ERR } else { ERR_FORMAT };
        }
        if property(obj, a).is_some() { ERR_UNSUPPORTED } else { ERR_UNKNOWN_PROPERTY }
    })
}

// ---------------------------------------------------------------------------------------------------------------
// IO

unsafe extern "C" fn start_io(_d: Driver, id: ObjectId, _client: u32) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        let Some(i) = device_index(id) else { return ERR_BAD_OBJECT };
        let mut dev = lock(i);
        if dev.clients == 0 { dev.clock.start(mach_absolute_time()); dev.ring.clear(); }
        dev.clients += 1;
        NO_ERR
    })
}
unsafe extern "C" fn stop_io(_d: Driver, id: ObjectId, _client: u32) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        let Some(i) = device_index(id) else { return ERR_BAD_OBJECT };
        let mut dev = lock(i);
        dev.clients = dev.clients.saturating_sub(1);
        NO_ERR
    })
}
unsafe extern "C" fn get_zero_time_stamp(_d: Driver, id: ObjectId, _client: u32, sample: *mut f64, host: *mut u64, seed: *mut u64) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        let Some(i) = device_index(id) else { return ERR_BAD_OBJECT };
        if sample.is_null() || host.is_null() || seed.is_null() { return ERR_UNSPECIFIED; }
        let (s, h) = lock(i).clock.zero_time_stamp(mach_absolute_time());
        *sample = s; *host = h; *seed = 1;
        NO_ERR
    })
}
unsafe extern "C" fn will_do_io_operation(_d: Driver, id: ObjectId, _client: u32, op: u32, will: *mut u8, in_place: *mut u8) -> OSStatus {
    if device_index(id).is_none() { return ERR_BAD_OBJECT; }
    if !will.is_null() { *will = u8::from(op == OP_READ_INPUT || op == OP_WRITE_MIX); }
    if !in_place.is_null() { *in_place = 1; }
    NO_ERR
}
unsafe extern "C" fn begin_io_operation(_d: Driver, id: ObjectId, _c: u32, _op: u32, _f: u32, _info: *const IoCycleInfo) -> OSStatus {
    if device_index(id).is_some() { NO_ERR } else { ERR_BAD_OBJECT }
}
unsafe extern "C" fn end_io_operation(_d: Driver, id: ObjectId, _c: u32, _op: u32, _f: u32, _info: *const IoCycleInfo) -> OSStatus {
    if device_index(id).is_some() { NO_ERR } else { ERR_BAD_OBJECT }
}
unsafe extern "C" fn do_io_operation(_d: Driver, id: ObjectId, stream: ObjectId, _client: u32, op: u32, frames: u32,
                                     info: *const IoCycleInfo, main: *mut c_void, _secondary: *mut c_void) -> OSStatus {
    guard(ERR_UNSPECIFIED, || {
        let Some(i) = device_index(id) else { return ERR_BAD_OBJECT };
        if info.is_null() || main.is_null() { return NO_ERR; }
        let frames = (frames as usize).min(RING_FRAMES);
        let buf = std::slice::from_raw_parts_mut(main as *mut f32, frames * CHANNELS);
        let info = &*info;
        let mut dev = lock(i);
        if op == OP_WRITE_MIX && stream == DEVICES[i].output {
            dev.ring.write(info.output_time.sample_time, buf);
        } else if op == OP_READ_INPUT && stream == DEVICES[i].input {
            dev.ring.take_out(info.input_time.sample_time, buf);
        }
        NO_ERR
    })
}
