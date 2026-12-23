//! One-shot tuning on VISE's game tick, only for the verified Xbox 1.0.2.1 radio implementation.
use crate::{game::*, log, probe::readable};
use std::sync::atomic::{AtomicU8, Ordering};

const IDLE: u8 = 0;
const REQUESTED: u8 = 1;
const SENT: u8 = 2;
const NO_RECEIVER: u8 = 3;
const UNSUPPORTED: u8 = 4;
const TIMEOUT: u8 = 5;
const CHECK_FAILED: u8 = 6;
const RESUME_REQUESTED: u8 = 7;
const AUTHORIZED: u8 = 8;
static STATUS: AtomicU8 = AtomicU8::new(IDLE);

pub fn request(resume: bool) {
    STATUS.store(
        if resume { RESUME_REQUESTED } else { REQUESTED },
        Ordering::Release,
    );
}
pub fn cancel() {
    STATUS.store(IDLE, Ordering::Release);
}
pub fn timeout() {
    STATUS.store(TIMEOUT, Ordering::Release);
}
pub fn status() -> &'static str {
    match STATUS.load(Ordering::Acquire) {
        REQUESTED | RESUME_REQUESTED => "pending",
        SENT => "sent",
        NO_RECEIVER => "no_receiver",
        UNSUPPORTED => "unsupported",
        TIMEOUT => "timeout",
        CHECK_FAILED => "receiver_unknown",
        AUTHORIZED => "authorized",
        _ => "idle",
    }
}

#[no_mangle]
pub extern "system" fn ym_phone_tune_pending() -> i32 {
    i32::from(matches!(
        STATUS.load(Ordering::Acquire),
        REQUESTED | RESUME_REQUESTED
    ))
}

pub fn take_authorized() -> bool {
    STATUS
        .compare_exchange(AUTHORIZED, IDLE, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

#[no_mangle]
pub unsafe extern "system" fn ym_phone_tune_checked_tick(receiver: i32) {
    let request = STATUS.load(Ordering::Acquire);
    if !matches!(request, REQUESTED | RESUME_REQUESTED)
        || STATUS
            .compare_exchange(request, SENT, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        return;
    }
    let result = match receiver {
        0 => NO_RECEIVER,
        1 | 2 if request == RESUME_REQUESTED => AUTHORIZED,
        1 | 2 => tune(),
        _ => CHECK_FAILED,
    };
    let _ = STATUS.compare_exchange(SENT, result, Ordering::AcqRel, Ordering::Acquire);
    log(&format!(
        "phone: receiver={} direct tune {}",
        receiver,
        status()
    ));
}

unsafe fn tune() -> u8 {
    if !crate::build_ok() || !crate::inject::installed() || crate::close::closing() {
        return UNSUPPORTED;
    }
    let image = crate::image_base();
    let clone = crate::setup::CLONE.load(Ordering::Acquire);
    if image == 0 || clone == 0 {
        return UNSUPPORTED;
    }

    // The first two routines resolve the local/vehicle emitter. The remaining routines are
    // used by AUDIO::_TURN_PLAYER_RADIO_ON and the radio override natives.
    const SITES: &[(usize, &[u8])] = &[
        (0x643db0, b"\x56\x53\x48\x83\xec\x28\x48\x89\xce\x89\xd3\x8b\x89\xa0\x0f\x00\x00\x48\x8b\x96\xa8\x0f\x00\x00"),
        (0x643e00, b"\x4c\x8b\x05\x31\x30\x51\x0a\xe9\x84\xe8\xd0\x04"),
        (0x19770a0, b"\x56\x48\x83\xec\x20\x48\x89\xce\x83\xfa\x03\x74\x1d\x45\x84\xc0\x75\x27\xe8\x39\x00\x00\x00\x48"),
        (0x2432760, b"\x48\x89\xc8\x8a\x4c\x24\x30\x44\x8a\x54\x24\x28\x48\x89\x10\xc7\x40\x08\xff\xff\xff\xff\x44\x89"),
        (0x173bd90, b"\x48\x83\xec\x38\x4c\x8b\x4a\x10\x48\x8d\x44\x24\x20\x48\x81\xc1\x90\x02\x00\x00\x4c\x89\x48\x10"),
        (0x14e4890, b"\xc5\xf8\x28\x0d\x98\x73\xc7\x04\xc5\xf8\x57\xc0\x48\xc7\x41\x20\x00\x00\x00\x00\x48\x89\xc8\xc5"),
        (0x14e4fc0, b"\x41\x57\x41\x56\x41\x55\x41\x54\x56\x57\x55\x53\x48\x81\xec\x08\x01\x00\x00\x49\x89\xcd\x8b\x4a"),
    ];
    if SITES.iter().any(|&(rva, bytes)| {
        !readable(image + rva, bytes.len())
            || std::slice::from_raw_parts((image + rva) as *const u8, bytes.len()) != bytes
    }) {
        return UNSUPPORTED;
    }
    let radio = radio_object(image);
    if radio == 0 || !readable(radio, 0x1001) {
        return NO_RECEIVER;
    }
    if !readable(clone, ST_ASSET + 8) || station_hash(clone) != crate::setup::RC_HASH {
        return UNSUPPORTED;
    }

    let active: unsafe extern "system" fn(usize, u32) -> usize =
        std::mem::transmute(image + 0x643db0);
    let local: unsafe extern "system" fn(u32, usize) -> usize =
        std::mem::transmute(image + 0x643e00);
    let already_on = radio_on(radio);
    let mut emitter = active(radio, u32::from(!already_on));
    if emitter == 0 {
        emitter = local(rd(radio + 0xfa0), rq(radio + 0xfa8));
    }
    if emitter == 0 || !readable(emitter, 0x3d8) {
        return NO_RECEIVER;
    }

    let flags: unsafe extern "system" fn(*mut u32, u32, u32) =
        std::mem::transmute(image + 0x19770a0);
    let make: unsafe extern "system" fn(*mut u64) -> usize = std::mem::transmute(image + 0x14e4890);
    let apply: unsafe extern "system" fn(usize, *const u64) -> u8 =
        std::mem::transmute(image + 0x14e4fc0);
    let mut token = 0xffffffff;
    flags(&mut token, 8, 0);
    if token == 0xffffffff {
        return NO_RECEIVER;
    }
    if already_on {
        let make_station: unsafe extern "system" fn(*mut u64, usize, u32, u32, u8, u8) -> usize =
            std::mem::transmute(image + 0x2432760);
        let apply_station: unsafe extern "system" fn(usize, *const u64, u32) =
            std::mem::transmute(image + 0x173bd90);
        let mut descriptor = [0u64; 3];
        make_station(descriptor.as_mut_ptr(), clone, token, 8, 1, 0);
        apply_station(emitter, descriptor.as_ptr(), 0);
        return SENT;
    }
    // As in the game's radio-on native, both activation fields are set to one.
    // Supply the actual station pointer, which is already in the game's station list.
    let mut descriptor = [0u64; 8];
    make(descriptor.as_mut_ptr());
    descriptor[0] = clone as u64;
    descriptor[4] = 0x0000_0001_0000_0001;
    descriptor[5] = (u64::from(token) << 32) | 8;
    let result = apply(emitter, descriptor.as_ptr());
    log(&format!(
        "phone: receiver activation result {result}; car={} radio_on={}",
        rq(radio + O_PLAYER_VEH) != 0,
        radio_on(radio)
    ));
    SENT
}
