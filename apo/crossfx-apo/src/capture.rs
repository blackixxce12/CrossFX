//! CrossFX's Windows 11 capture Audio Processing Object "CrossFX microphone"
//! (`crossfx_apo.dll`, same DLL as the render object; design rev 4 §6.4, plan W12-B).
//!
//! A second CLSID (`7C4E2A91-…`) with hand-written aggregatable COM vtables, an inner
//! non-delegating `IUnknown` and outer delegating `IUnknown`s. It implements the base APO
//! interfaces plus `IApoAcousticEchoCancellation`, `IApoAcousticEchoCancellation2`,
//! `IApoAuxiliaryInputConfiguration` and `IApoAuxiliaryInputRT` (the render object answers
//! `E_NOINTERFACE` for all four). The AEC interfaces exist only on this capture object.
//!
//! * Processing runs only in the modes the build constant `MIC_APO` selects (DEFAULT, and RAW
//!   where the microphone's mode list names it) and only when the CAPX `User` capture blob is live and engaged at `LockForProcess`; every
//!   other mode / format / lock is bit-exact pass-through. Out-of-scope microphone formats
//!   (outside float32 8–384 kHz 1–8 channels) are accepted `S_OK` as pass-through and reported
//!   `unsupported_format`.
//! * `GetEffectsList` reports one non-controllable capture discovery GUID and never an AEC GUID.
//! * One non-RT watcher thread runs per locked processing-mode object (same hardened lifecycle as
//!   the render object): `RegNotifyChangeKeyValue` on the endpoint's `User` key, 250 ms poll when
//!   the key is absent, 1 s tick, re-read through CAPX, fail-closed decode, publish through a
//!   wait-free triple buffer, write the `CFXJ` capture heartbeat to the `Volatile` store. While
//!   the blob asks for them, the same thread wakes some thirty times a second and writes the
//!   `CFXN` live meters, which `APOProcess` hands it through a triple buffer of their own.
//! * `AcceptInput` (render-side thread, not synchronised with `APOProcess`) copies the packet,
//!   the `BUFFER_SILENT` flag and the QPC time stamp (only when the property signature is
//!   `'ACP2'`) into a preallocated wait-free SPSC packet ring. `APOProcess` drains it into the
//!   shared `FarFifo` on the microphone's clock, then runs the canceller, the presence test and
//!   the voice chain. No allocation, lock, syscall or log on the RT paths.

#![allow(unused_unsafe)]

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::mem::{ManuallyDrop, offset_of, size_of};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crossfx_core::apo::{
    APO_CAPTURE_BLOB_MAJOR, APO_CAPTURE_DISCOVERY_GUID_U128, APO_CAPTURE_FMTID_U128,
    APO_CAPTURE_HEARTBEAT_PID, APO_CAPTURE_METERS_PID, APO_CAPTURE_MODE_RAW,
    APO_CAPTURE_PARAMS_PID, APO_CAPTURE_RAW_HEARTBEAT_PID, APO_CAPTURE_RAW_METERS_PID,
    APO_CAPTURE_REFERENCE_ID_MAX, APO_CONTEXT_GUID, APO_CONTEXT_GUID_U128, ApoAckState,
    ApoCaptureBlob, ApoCaptureHeartbeat, ApoCaptureMeters, CLSID_CAPTURE_APO_U128, EchoVerdict,
    MIC_APO, capture_channels_in_scope, decode_capture_blob, encode_capture_heartbeat,
    encode_capture_meters, mic_apo_processes,
};
use triple_buffer::TripleBuffer;
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, HANDLE,
    PROPERTYKEY, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::{
    APO_CONNECTION_DESCRIPTOR, APO_CONNECTION_PROPERTY, APO_CONNECTION_PROPERTY_V2,
    APO_FLAG_DEFAULT, APO_NOTIFICATION, APO_NOTIFICATION_DESCRIPTOR,
    APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE, APO_REG_PROPERTIES,
    APOERR_ALREADY_INITIALIZED, APOERR_APO_LOCKED, APOERR_FORMAT_NOT_SUPPORTED,
    APOERR_INVALID_INPUTID, APOERR_NUM_CONNECTIONS_INVALID, APOInitSystemEffects,
    APOInitSystemEffects2, APOInitSystemEffects3, AUDIO_SYSTEMEFFECT, AUDIO_SYSTEMEFFECT_STATE,
    AUDIO_SYSTEMEFFECT_STATE_ON, AUDIO_SYSTEMEFFECTS_PROPERTY_CHANGE_APO_NOTIFICATION_DESCRIPTOR,
    BUFFER_SILENT, BUFFER_VALID, IApoAcousticEchoCancellation, IApoAuxiliaryInputConfiguration,
    IApoAuxiliaryInputConfiguration_Vtbl, IApoAuxiliaryInputRT, IApoAuxiliaryInputRT_Vtbl,
    IAudioMediaType, IAudioProcessingObject, IAudioProcessingObject_Vtbl,
    IAudioProcessingObjectConfiguration, IAudioProcessingObjectConfiguration_Vtbl,
    IAudioProcessingObjectNotifications, IAudioProcessingObjectNotifications_Vtbl,
    IAudioProcessingObjectRT, IAudioProcessingObjectRT_Vtbl, IAudioSystemEffects,
    IAudioSystemEffects_Vtbl, IAudioSystemEffects2, IAudioSystemEffects2_Vtbl,
    IAudioSystemEffects3, IAudioSystemEffects3_Vtbl, UNCOMPRESSEDAUDIOFORMAT,
};
use windows::Win32::Media::Audio::{
    AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER, AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_VOLATILE,
    IMMDevice_Vtbl, IMMDeviceCollection_Vtbl,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Variant::{VARENUM, VT_BLOB, VT_LPWSTR};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore_Vtbl;
use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PWSTR};

use crate::LIVE;
use crate::capture_shell::{CORE_RATE, CaptureShell, MAX_QUANTUM_FRAMES, MAX_RATE, MIN_RATE};

const CLSID_CAPTURE_APO: GUID = GUID::from_u128(CLSID_CAPTURE_APO_U128);
const CONTEXT_GUID: GUID = GUID::from_u128(APO_CONTEXT_GUID_U128);
const DISCOVERY_GUID: GUID = GUID::from_u128(APO_CAPTURE_DISCOVERY_GUID_U128);
const PARAMS_FMTID: GUID = GUID::from_u128(APO_CAPTURE_FMTID_U128);
/// `IApoAcousticEchoCancellation2` IID from the SDK (`audioenginebaseapo.h`).
const IID_APO_ACOUSTIC_ECHO_CANCELLATION2: GUID =
    GUID::from_u128(0xF235_855F_F06D_45B3_A63F_EE4B_7150_9DC2);
const MODE_DEFAULT_GUID: GUID = GUID::from_u128(0xC18E_2F7E_933D_4965_B7D1_1EEF_228D_2AF3);
const ID_CAP: usize = 512;

static PARAMS_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_CAPTURE_PARAMS_PID,
};
static HEARTBEAT_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_CAPTURE_HEARTBEAT_PID,
};
static METERS_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_CAPTURE_METERS_PID,
};
static RAW_METERS_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_CAPTURE_RAW_METERS_PID,
};
static RAW_HEARTBEAT_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_CAPTURE_RAW_HEARTBEAT_PID,
};
/// Monotonic `LockForProcess` serial shared across the DLL's objects.
static LOCK_SERIAL: AtomicU32 = AtomicU32::new(0);

/// `APO_CONNECTION_PROPERTY_V2_SIGNATURE`: the C literal `'ACP2'`, whose first character is the
/// number's highest byte.
const SIGNATURE_ACP2: u32 = u32::from_be_bytes(*b"ACP2");

/// The QPC stamp of a connection property that may be an `APO_CONNECTION_PROPERTY_V2`.
///
/// # Safety
/// `connection` must point to a readable property, of the length its signature says; it need not
/// be aligned.
unsafe fn qpc_stamp(connection: *const APO_CONNECTION_PROPERTY) -> Option<u64> {
    // SAFETY: the caller's promise; the longer structure is read only where it is one.
    unsafe {
        let property = core::ptr::read_unaligned(connection);
        (property.u32Signature == SIGNATURE_ACP2).then(|| {
            core::ptr::read_unaligned(connection.cast::<APO_CONNECTION_PROPERTY_V2>()).u64QPCTime
        })
    }
}

#[inline]
fn now_filetime() -> u64 {
    crate::now_filetime()
}

/// A manual vtable for `IApoAcousticEchoCancellation2` (not in the `windows 0.101` bindings):
/// the marker's `IUnknown` prefix followed by `GetDesiredReferenceStreamProperties`.
#[repr(C)]
struct IApoAcousticEchoCancellation2_Vtbl {
    base__: IUnknown_Vtbl,
    GetDesiredReferenceStreamProperties:
        unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
}

// ================================================================================================
// Reference packet ring (AcceptInput producer -> APOProcess consumer)
// ================================================================================================

/// More reference packets than this waiting for one `APOProcess`, a quarter of a second of them
/// at 10 ms each, are no jitter: the microphone's stream has only just started, or stood still.
const MOST_WAITING: u32 = 25;

struct RefSlot {
    meta: UnsafeCell<SlotMeta>,
    data: UnsafeCell<Vec<u8>>,
}

#[derive(Clone, Copy, Default)]
struct SlotMeta {
    frames: u32,
    silent: bool,
    has_stamp: bool,
    stamp: u64,
}

/// Wait-free single-producer single-consumer packet ring sized in `AddAuxiliaryInput`.
struct RefRing {
    slots: Vec<RefSlot>,
    capacity: usize,
    channels: usize,
    max_frames: usize,
    produced: AtomicU32,
    consumed: AtomicU32,
    dropped: AtomicU64,
    packets: AtomicU64,
}

// SAFETY: single producer (`AcceptInput`) writes a slot only while `produced - consumed` leaves
// room, then publishes it with a Release store of `produced`; the single consumer (`APOProcess`)
// reads a slot only after observing `produced != consumed` with Acquire, and publishes its
// advance of `consumed` with Release before the producer may reuse the slot.
unsafe impl Send for RefRing {}
unsafe impl Sync for RefRing {}

impl RefRing {
    fn try_new(max_frames: usize, channels: usize) -> Result<Self, ()> {
        let channels = channels.clamp(1, 8);
        let max_frames = max_frames.clamp(1, 65_536);
        let bytes = max_frames
            .checked_mul(channels)
            .and_then(|s| s.checked_mul(4))
            .ok_or(())?;
        let slots_fit = (2_000_000 / bytes.max(1)).clamp(4, 64);
        let mut slots = Vec::new();
        slots.try_reserve_exact(slots_fit).map_err(|_| ())?;
        for _ in 0..slots_fit {
            let data = crossfx_aec::lane::try_filled(bytes, 0_u8)?;
            slots.push(RefSlot {
                meta: UnsafeCell::new(SlotMeta::default()),
                data: UnsafeCell::new(data),
            });
        }
        Ok(Self {
            slots,
            capacity: slots_fit,
            channels,
            max_frames,
            produced: AtomicU32::new(0),
            consumed: AtomicU32::new(0),
            dropped: AtomicU64::new(0),
            packets: AtomicU64::new(0),
        })
    }

    /// How many packets wait for the consumer.
    fn pending(&self) -> u32 {
        let produced = self.produced.load(Ordering::Acquire);
        produced.wrapping_sub(self.consumed.load(Ordering::Relaxed))
    }

    /// Whether what waits is a backlog: more than [`MOST_WAITING`], or a full ring. A ring of
    /// large packets has fewer places than that, and is full before the count says so.
    fn is_backlogged(&self) -> bool {
        let pending = self.pending();
        pending > MOST_WAITING || pending as usize >= self.capacity
    }

    /// Drop queued packets without touching slots: the consumer's to call, or a lock's while no
    /// RT runs. Real-time safe.
    fn clear_pending(&self) {
        let produced = self.produced.load(Ordering::Acquire);
        self.consumed.store(produced, Ordering::Release);
    }

    /// Producer side (`AcceptInput`): copy a packet into the next free slot; drop it whole and
    /// count it when the ring is full. Real-time safe: no allocation, lock or syscall.
    ///
    /// # Safety
    /// `src` must be readable for `frames * channels * 4` bytes when `!silent`.
    unsafe fn offer(
        &self,
        frames: usize,
        silent: bool,
        has_stamp: bool,
        stamp: u64,
        src: *const u8,
    ) -> bool {
        if frames == 0 {
            return false;
        }
        // Drop the whole oversized packet: a truncated packet would silently shorten the far
        // end and move the alignment, which is worse than one packet of silence.
        if frames > self.max_frames {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let prod = self.produced.load(Ordering::Relaxed);
        let cons = self.consumed.load(Ordering::Acquire);
        if prod.wrapping_sub(cons) >= self.capacity as u32 {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let idx = (prod as usize) % self.capacity;
        let slot = &self.slots[idx];
        // SAFETY: the producer owns this slot until it publishes `produced`.
        unsafe {
            *slot.meta.get() = SlotMeta {
                frames: frames as u32,
                silent,
                has_stamp,
                stamp,
            };
            if !silent && !src.is_null() {
                let bytes = frames * self.channels * 4;
                let data = &mut *slot.data.get();
                if bytes <= data.len() {
                    core::ptr::copy_nonoverlapping(src, data.as_mut_ptr(), bytes);
                }
            }
        }
        self.produced.store(prod.wrapping_add(1), Ordering::Release);
        self.packets.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Consumer side (`APOProcess`): walk every queued packet, calling `f(frames, silent,
    /// stamp, samples)`; `samples` is the interleaved little-endian float32 bytes (or `None` for
    /// silence). Real-time safe: no allocation, lock or syscall.
    fn drain(&self, mut f: impl FnMut(usize, bool, Option<u64>, Option<&[u8]>)) {
        let mut cons = self.consumed.load(Ordering::Relaxed);
        loop {
            let prod = self.produced.load(Ordering::Acquire);
            if cons == prod {
                break;
            }
            let idx = (cons as usize) % self.capacity;
            let slot = &self.slots[idx];
            // SAFETY: the consumer owns this slot until it advances `consumed`.
            let meta = unsafe { *slot.meta.get() };
            let bytes = if meta.silent {
                None
            } else {
                let data = unsafe { &*slot.data.get() };
                let len = (meta.frames as usize)
                    .saturating_mul(self.channels)
                    .saturating_mul(4)
                    .min(data.len());
                Some(&data[..len])
            };
            f(
                meta.frames as usize,
                meta.silent,
                meta.has_stamp.then_some(meta.stamp),
                bytes,
            );
            cons = cons.wrapping_add(1);
            self.consumed.store(cons, Ordering::Release);
        }
    }
}

// ================================================================================================
// Shared state
// ================================================================================================

struct CaptureNonRt {
    device: *mut c_void,
    endpoint_id: [u16; ID_CAP],
    id_len: usize,
    initialized: bool,
    discovery_only: bool,
    processing_mode: bool,
    mode_code: u32,
    unsupported_format: bool,
    out_of_memory: bool,
    locked_engaged_at_lock: bool,
    ref_bad: bool,
    raw_blob: Option<ApoCaptureBlob>,
    last_published: Option<ApoCaptureBlob>,
    applied_major: u16,
    applied_minor: u16,
    reference_id: [u16; APO_CAPTURE_REFERENCE_ID_MAX],
    reference_len: u16,
    ref_format: Option<(bool, u32, usize)>,
    aux_id: u32,
    aux_active: bool,
}

impl Default for CaptureNonRt {
    fn default() -> Self {
        Self {
            device: null_mut(),
            endpoint_id: [0; ID_CAP],
            id_len: 0,
            initialized: false,
            discovery_only: false,
            processing_mode: false,
            mode_code: 0,
            unsupported_format: false,
            out_of_memory: false,
            locked_engaged_at_lock: false,
            ref_bad: false,
            raw_blob: None,
            last_published: None,
            applied_major: 0,
            applied_minor: 0,
            reference_id: [0; APO_CAPTURE_REFERENCE_ID_MAX],
            reference_len: 0,

            ref_format: None,
            aux_id: 0,
            aux_active: false,
        }
    }
}

impl Drop for CaptureNonRt {
    fn drop(&mut self) {
        if !self.device.is_null() {
            // SAFETY: the reference was acquired at `Initialize` and is released once.
            unsafe { com_release(self.device) };
            self.device = null_mut();
        }
    }
}

struct CaptureShared {
    non_rt: Mutex<CaptureNonRt>,
    watcher: Mutex<Option<crate::watcher::Watcher>>,
    watcher_epoch: AtomicU64,
    processing_mode: AtomicBool,
    has_device: AtomicBool,
    active: AtomicBool,
    locked: AtomicBool,
    channels: AtomicU32,
    sample_rate: AtomicU32,
    lock_serial: AtomicU32,
    last_generation: AtomicU32,
    last_engaged: AtomicBool,
    lease_budget: AtomicU64,
    latency_100ns: AtomicI64,
    frames_total: AtomicU64,
    processed_frames: AtomicU64,
    echo_verdict: AtomicU32,
    cap_held: AtomicBool,
    echo_cancel_on: AtomicBool,
    ref_rate: AtomicU32,
    ref_channels: AtomicU32,
    ref_packets: AtomicU64,
    aux_id: AtomicU32,
    qpc_freq: AtomicU64,
    tb_in: UnsafeCell<triple_buffer::Input<ApoCaptureBlob>>,
    tb_out: UnsafeCell<triple_buffer::Output<ApoCaptureBlob>>,
    /// Written by `APOProcess` alone, read by the watcher with `non_rt` held.
    meters_in: UnsafeCell<triple_buffer::Input<ApoCaptureMeters>>,
    meters_out: UnsafeCell<triple_buffer::Output<ApoCaptureMeters>>,
    /// How often `meters_in` was written: what the watcher tells new meters by.
    meters_count: AtomicU64,
    shell: UnsafeCell<Option<CaptureShell>>,
    ref_ring: UnsafeCell<Option<RefRing>>,
}

// SAFETY: non-RT fields are guarded by `non_rt`; triple buffers have one writer and one reader
// by contract; `shell` is non-RT while unlocked and RT-owned while locked (COM forbids concurrent
// Lock/Unlock/Reset/Process); `ref_ring` is mutated non-RT only while unlocked, its SPSC atomics
// order the producer/consumer sides while locked.
unsafe impl Send for CaptureShared {}
unsafe impl Sync for CaptureShared {}

impl CaptureShared {
    fn new() -> Arc<Self> {
        let (tb_in, tb_out) = TripleBuffer::new(&ApoCaptureBlob::default()).split();
        let (meters_in, meters_out) = TripleBuffer::new(&ApoCaptureMeters::default()).split();
        let mut freq: i64 = 0;
        // SAFETY: plain out-pointer query; user-mode.
        let ok = unsafe { QueryPerformanceFrequency(&raw mut freq) }.is_ok() && freq > 0;
        Arc::new(Self {
            non_rt: Mutex::new(CaptureNonRt::default()),
            watcher: Mutex::new(None),
            watcher_epoch: AtomicU64::new(0),
            processing_mode: AtomicBool::new(false),
            has_device: AtomicBool::new(false),
            active: AtomicBool::new(false),
            locked: AtomicBool::new(false),
            channels: AtomicU32::new(1),
            sample_rate: AtomicU32::new(48_000),
            lock_serial: AtomicU32::new(0),
            last_generation: AtomicU32::new(0),
            last_engaged: AtomicBool::new(false),
            lease_budget: AtomicU64::new(0),
            latency_100ns: AtomicI64::new(0),
            frames_total: AtomicU64::new(0),
            processed_frames: AtomicU64::new(0),
            echo_verdict: AtomicU32::new(0),
            cap_held: AtomicBool::new(false),
            echo_cancel_on: AtomicBool::new(false),
            ref_rate: AtomicU32::new(0),
            ref_channels: AtomicU32::new(0),
            ref_packets: AtomicU64::new(0),
            aux_id: AtomicU32::new(0),
            qpc_freq: AtomicU64::new(if ok { freq as u64 } else { 10_000_000 }),
            tb_in: UnsafeCell::new(tb_in),
            tb_out: UnsafeCell::new(tb_out),
            meters_in: UnsafeCell::new(meters_in),
            meters_out: UnsafeCell::new(meters_out),
            meters_count: AtomicU64::new(0),
            shell: UnsafeCell::new(None),
            ref_ring: UnsafeCell::new(None),
        })
    }

    fn id<'a>(&self, nonrt: &'a CaptureNonRt) -> &'a [u16] {
        &nonrt.endpoint_id[..nonrt.id_len.min(ID_CAP)]
    }
}

#[inline]
unsafe fn vt<T>(itf: *mut c_void) -> *const T {
    unsafe { *(itf as *const *const T) }
}

#[inline]
unsafe fn com_add_ref(p: *mut c_void) -> u32 {
    unsafe { ((*vt::<IUnknown_Vtbl>(p)).AddRef)(p) }
}

#[inline]
unsafe fn com_release(p: *mut c_void) -> u32 {
    unsafe { ((*vt::<IUnknown_Vtbl>(p)).Release)(p) }
}

// ================================================================================================
// Capture APO COM object
// ================================================================================================

#[repr(C)]
struct CaptureApo {
    vtbl_apo: *const IAudioProcessingObject_Vtbl,
    vtbl_rt: *const IAudioProcessingObjectRT_Vtbl,
    vtbl_cfg: *const IAudioProcessingObjectConfiguration_Vtbl,
    vtbl_fx3: *const IAudioSystemEffects3_Vtbl,
    vtbl_notif: *const IAudioProcessingObjectNotifications_Vtbl,
    vtbl_aec: *const IApoAcousticEchoCancellation2_Vtbl,
    vtbl_aux: *const IApoAuxiliaryInputConfiguration_Vtbl,
    vtbl_auxrt: *const IApoAuxiliaryInputRT_Vtbl,
    vtbl_inner: *const IUnknown_Vtbl,
    ref_count: AtomicU32,
    outer: *mut c_void,
    core: Arc<CaptureShared>,
}

impl CaptureApo {
    #[inline]
    unsafe fn base(this: *mut c_void, field_offset: usize) -> *mut Self {
        unsafe { (this as *mut u8).sub(field_offset) as *mut Self }
    }

    fn try_new(outer: *mut c_void) -> Result<*mut Self, ()> {
        LIVE.fetch_add(1, Ordering::Relaxed);
        Ok(Box::into_raw(Box::new(Self {
            vtbl_apo: &VT_APO,
            vtbl_rt: &VT_RT,
            vtbl_cfg: &VT_CFG,
            vtbl_fx3: &VT_FX3,
            vtbl_notif: &VT_NOTIF,
            vtbl_aec: &VT_AEC,
            vtbl_aux: &VT_AUX,
            vtbl_auxrt: &VT_AUXRT,
            vtbl_inner: &VT_INNER,
            ref_count: AtomicU32::new(1),
            outer,
            core: CaptureShared::new(),
        })))
    }
}

impl Drop for CaptureApo {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.core.watcher.lock() {
            let watcher = slot.take();
            if watcher.is_some() {
                self.core.watcher_epoch.fetch_add(1, Ordering::AcqRel);
            }
            drop(slot);
            drop(watcher);
        }
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) unsafe fn create_instance(
    punk_outer: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        *ppv = null_mut();
        let riid = *riid;
        if !punk_outer.is_null() {
            if riid != IUnknown::IID {
                return CLASS_E_NOAGGREGATION;
            }
            let Ok(apo) = CaptureApo::try_new(punk_outer) else {
                return E_OUTOFMEMORY;
            };
            *ppv = &raw mut (*apo).vtbl_inner as *mut c_void;
            S_OK
        } else {
            let Ok(apo) = CaptureApo::try_new(null_mut()) else {
                return E_OUTOFMEMORY;
            };
            let inner = &raw mut (*apo).vtbl_inner as *mut c_void;
            (*apo).outer = inner;
            let hr = inner_qi(inner, &raw const riid, ppv);
            inner_release(inner);
            hr
        }
    })
}

// ---- inner non-delegating IUnknown -------------------------------------------------------------

unsafe extern "system" fn inner_qi(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if ppv.is_null() || iid.is_null() {
            return E_POINTER;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_inner));
        let iid = *iid;
        let found: *mut c_void = if iid == IUnknown::IID {
            &raw mut (*apo).vtbl_inner as *mut c_void
        } else if iid == IAudioProcessingObject::IID {
            &raw mut (*apo).vtbl_apo as *mut c_void
        } else if iid == IAudioProcessingObjectRT::IID {
            &raw mut (*apo).vtbl_rt as *mut c_void
        } else if iid == IAudioProcessingObjectConfiguration::IID {
            &raw mut (*apo).vtbl_cfg as *mut c_void
        } else if iid == IAudioSystemEffects3::IID
            || iid == IAudioSystemEffects2::IID
            || iid == IAudioSystemEffects::IID
        {
            &raw mut (*apo).vtbl_fx3 as *mut c_void
        } else if iid == IAudioProcessingObjectNotifications::IID {
            &raw mut (*apo).vtbl_notif as *mut c_void
        } else if iid == IApoAcousticEchoCancellation::IID
            || iid == IID_APO_ACOUSTIC_ECHO_CANCELLATION2
        {
            &raw mut (*apo).vtbl_aec as *mut c_void
        } else if iid == IApoAuxiliaryInputConfiguration::IID {
            &raw mut (*apo).vtbl_aux as *mut c_void
        } else if iid == IApoAuxiliaryInputRT::IID {
            &raw mut (*apo).vtbl_auxrt as *mut c_void
        } else {
            *ppv = null_mut();
            return E_NOINTERFACE;
        };
        let itf_vtbl = *(found as *const *const IUnknown_Vtbl);
        ((*itf_vtbl).AddRef)(found);
        *ppv = found;
        S_OK
    })
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    let apo = unsafe { CaptureApo::base(this, offset_of!(CaptureApo, vtbl_inner)) };
    unsafe { (*apo).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    let apo = unsafe { CaptureApo::base(this, offset_of!(CaptureApo, vtbl_inner)) };
    let prev = unsafe { (*apo).ref_count.fetch_sub(1, Ordering::AcqRel) };
    if prev == 1 {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            drop(Box::from_raw(apo));
        }));
        0
    } else {
        prev - 1
    }
}

// ---- delegating outer IUnknown -----------------------------------------------------------------

#[inline]
unsafe fn outer_vtbl(outer: *mut c_void) -> *const IUnknown_Vtbl {
    unsafe { *(outer as *const *const IUnknown_Vtbl) }
}

unsafe extern "system" fn deleg_qi<const OFF: usize>(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    let outer = unsafe { (*CaptureApo::base(this, OFF)).outer };
    unsafe { ((*outer_vtbl(outer)).QueryInterface)(outer, iid, ppv) }
}

unsafe extern "system" fn deleg_add_ref<const OFF: usize>(this: *mut c_void) -> u32 {
    let outer = unsafe { (*CaptureApo::base(this, OFF)).outer };
    unsafe { ((*outer_vtbl(outer)).AddRef)(outer) }
}

unsafe extern "system" fn deleg_release<const OFF: usize>(this: *mut c_void) -> u32 {
    let outer = unsafe { (*CaptureApo::base(this, OFF)).outer };
    unsafe { ((*outer_vtbl(outer)).Release)(outer) }
}

const fn deleg_unknown<const OFF: usize>() -> IUnknown_Vtbl {
    IUnknown_Vtbl {
        QueryInterface: deleg_qi::<OFF>,
        AddRef: deleg_add_ref::<OFF>,
        Release: deleg_release::<OFF>,
    }
}

// ---- CAPX property store (non-RT) --------------------------------------------------------------

unsafe fn read_control_blob(store: *mut c_void) -> Option<ApoCaptureBlob> {
    let mut pv = ManuallyDrop::new(PROPVARIANT::default());
    let hr = unsafe {
        ((*vt::<IPropertyStore_Vtbl>(store)).GetValue)(store, &raw const PARAMS_KEY, &raw mut *pv)
    };
    if hr.is_err() {
        return None;
    }
    let inner = unsafe { &*pv.Anonymous.Anonymous };
    let vtype: VARENUM = inner.vt;
    let parsed = if vtype == VT_BLOB {
        let blob = unsafe { inner.Anonymous.blob };
        if blob.pBlobData.is_null()
            || blob.cbSize == 0
            || (blob.cbSize as usize) > crossfx_core::apo::APO_BLOB_MAX_LEN
        {
            None
        } else {
            let slice =
                unsafe { core::slice::from_raw_parts(blob.pBlobData, blob.cbSize as usize) };
            decode_capture_blob(slice)
        }
    } else {
        None
    };
    let _ = unsafe { PropVariantClear(&raw mut *pv) };
    parsed
}

fn publish_blob(shared: &CaptureShared, nonrt: &mut CaptureNonRt, blob: ApoCaptureBlob) -> bool {
    if nonrt.last_published == Some(blob) {
        return false;
    }
    nonrt.last_published = Some(blob);
    shared
        .last_generation
        .store(blob.generation, Ordering::Relaxed);
    shared.last_engaged.store(blob.engaged, Ordering::Relaxed);
    shared
        .lease_budget
        .store(blob.budget_frames, Ordering::Relaxed);
    // SAFETY: `non_rt` is held and the RT side only reads `tb_out`.
    unsafe {
        (*shared.tb_in.get()).write(blob);
    }
    true
}

fn refresh_from_device(shared: &CaptureShared, nonrt: &mut CaptureNonRt) -> bool {
    let rate = shared.sample_rate.load(Ordering::Relaxed);
    let dev = nonrt.device;
    let parsed = if dev.is_null() {
        None
    } else {
        let mut store: *mut c_void = null_mut();
        let hr = unsafe { crate::open_fx_store(dev, false, STGM_READ.0, &mut store) };
        if hr.is_ok() && !store.is_null() {
            let parsed = unsafe { read_control_blob(store) };
            unsafe { com_release(store) };
            parsed
        } else {
            None
        }
    };
    match parsed {
        Some(raw) => {
            // Taken after the read: CrossFX may renew the lease while the store is being read,
            // and a stamp later than this time counts as stale.
            let effective = raw.published_at(now_filetime(), rate);
            nonrt.applied_major = APO_CAPTURE_BLOB_MAJOR;
            nonrt.applied_minor = crossfx_core::apo::APO_CAPTURE_BLOB_KNOWN_MINOR;
            nonrt.raw_blob = Some(raw);
            publish_blob(shared, nonrt, effective)
        }
        None => {
            nonrt.raw_blob = None;
            publish_blob(shared, nonrt, ApoCaptureBlob::default())
        }
    }
}

fn capture_ack_state(shared: &CaptureShared, nonrt: &CaptureNonRt) -> ApoAckState {
    let locked = shared.locked.load(Ordering::Acquire);
    // Terminal states belong to the active lock only: after Unlock the final heartbeat must
    // report pass-through (or disengaged), never the stale OOM/unsupported-format terminal.
    if locked {
        if nonrt.out_of_memory {
            return ApoAckState::OutOfMemory;
        }
        if nonrt.unsupported_format {
            return ApoAckState::UnsupportedFormat;
        }
    }
    let live = locked
        && shared.active.load(Ordering::Acquire)
        && nonrt.locked_engaged_at_lock
        && nonrt
            .last_published
            .as_ref()
            .is_some_and(|b| b.engaged && b.params.power)
        && shared.lease_budget.load(Ordering::Relaxed) > 0;
    if live {
        // The voice chain runs either way: this says that the echo cancelling asked for does not.
        if nonrt.ref_bad && nonrt.last_published.is_some_and(|b| b.echo_cancel) {
            ApoAckState::ReferenceFormat
        } else {
            ApoAckState::Processing
        }
    } else if nonrt.raw_blob.is_some() {
        ApoAckState::Disengaged
    } else {
        ApoAckState::PassThrough
    }
}

fn build_heartbeat(shared: &CaptureShared, nonrt: &CaptureNonRt) -> ApoCaptureHeartbeat {
    let ref_len = usize::from(nonrt.reference_len).min(APO_CAPTURE_REFERENCE_ID_MAX);
    let mut reference_id = [0_u16; APO_CAPTURE_REFERENCE_ID_MAX];
    reference_id[..ref_len].copy_from_slice(&nonrt.reference_id[..ref_len]);
    let (ref_rate, ref_channels) = match nonrt.ref_format {
        Some((_, rate, ch)) if nonrt.aux_active => (rate, ch as u32),
        _ => (0, 0),
    };
    ApoCaptureHeartbeat {
        pid: std::process::id(),
        lock_serial: shared.lock_serial.load(Ordering::Relaxed),
        mode: nonrt.mode_code,
        applied_generation: shared.last_generation.load(Ordering::Relaxed),
        applied_major: nonrt.applied_major,
        applied_minor: nonrt.applied_minor,
        state: capture_ack_state(shared, nonrt),
        sample_rate: shared.sample_rate.load(Ordering::Relaxed),
        channels: shared.channels.load(Ordering::Relaxed),
        echo_cancel: shared.echo_cancel_on.load(Ordering::Relaxed),
        cap_held: shared.cap_held.load(Ordering::Relaxed),
        echo_verdict: EchoVerdict::from_u32(shared.echo_verdict.load(Ordering::Relaxed)),
        reference_len: ref_len as u16,
        reference_id,
        ref_rate,
        ref_channels,
        ref_packets: shared.ref_packets.load(Ordering::Relaxed),
        frames_total: shared.frames_total.load(Ordering::Relaxed),
        processed_frames: shared.processed_frames.load(Ordering::Relaxed),
        written_at: now_filetime(),
        budget_left_frames: shared.lease_budget.load(Ordering::Relaxed),
    }
}

fn write_heartbeat(shared: &CaptureShared, nonrt: &CaptureNonRt) -> bool {
    if nonrt.device.is_null() {
        return false;
    }
    put_heartbeat(nonrt, &build_heartbeat(shared, nonrt))
}

/// Write `heartbeat` where the object's mode has its place.
fn put_heartbeat(nonrt: &CaptureNonRt, heartbeat: &ApoCaptureHeartbeat) -> bool {
    let key = if nonrt.mode_code == APO_CAPTURE_MODE_RAW {
        &RAW_HEARTBEAT_KEY
    } else {
        &HEARTBEAT_KEY
    };
    let mut bytes = encode_capture_heartbeat(heartbeat);
    unsafe { crate::write_blob_property(nonrt.device, true, key, &mut bytes) }
}

// ---- watcher (non-RT thread) -------------------------------------------------------------------

struct WatchLocal {
    last_heartbeat: Option<ApoCaptureHeartbeat>,
    /// [`CaptureShared::meters_count`] of the meters last seen.
    meters_seen: u64,
}

/// What of a heartbeat is worth writing at once: all but the clock and the counters, which move
/// with every look and are written once a second.
fn heartbeat_news(heartbeat: &ApoCaptureHeartbeat) -> ApoCaptureHeartbeat {
    ApoCaptureHeartbeat {
        written_at: 0,
        frames_total: 0,
        processed_frames: 0,
        ref_packets: 0,
        budget_left_frames: u64::from(heartbeat.budget_left_frames != 0),
        ..*heartbeat
    }
}

fn on_watcher_wake(
    shared: &CaptureShared,
    local: &mut WatchLocal,
    wake: crate::watcher::Wake,
    epoch: u64,
) -> crate::watcher::WakeMode {
    let idle = crate::watcher::WakeMode::Idle;
    let Ok(mut nonrt) = shared.non_rt.lock() else {
        return idle;
    };
    if shared.watcher_epoch.load(Ordering::Acquire) != epoch {
        return idle;
    }
    if !shared.locked.load(Ordering::Acquire) || nonrt.discovery_only || nonrt.device.is_null() {
        return idle;
    }
    if wake.refresh {
        refresh_from_device(shared, &mut nonrt);
    }
    let hb = build_heartbeat(shared, &nonrt);
    let news = Some(heartbeat_news(&hb)) != local.last_heartbeat.as_ref().map(heartbeat_news);
    if wake.refresh || wake.heartbeat || news {
        put_heartbeat(&nonrt, &hb);
        local.last_heartbeat = Some(hb);
    }
    if !nonrt.last_published.is_some_and(|blob| blob.meters) {
        return idle;
    }
    let count = shared.meters_count.load(Ordering::Acquire);
    if count == local.meters_seen {
        return crate::watcher::WakeMode::WatchFrames;
    }
    if wake.meters {
        local.meters_seen = count;
        // SAFETY: the buffer's one reader is a watcher that holds `non_rt`.
        let meters = unsafe { *(*shared.meters_out.get()).read() };
        put_meters(shared, &nonrt, meters);
    }
    crate::watcher::WakeMode::FastMeters
}

/// Write `meters` where the object's mode has its place.
fn put_meters(shared: &CaptureShared, nonrt: &CaptureNonRt, meters: ApoCaptureMeters) {
    let key = if nonrt.mode_code == APO_CAPTURE_MODE_RAW {
        &RAW_METERS_KEY
    } else {
        &METERS_KEY
    };
    let mut bytes = encode_capture_meters(&ApoCaptureMeters {
        pid: std::process::id(),
        lock_serial: shared.lock_serial.load(Ordering::Relaxed),
        written_at: now_filetime(),
        ..meters
    });
    unsafe { crate::write_blob_property(nonrt.device, true, key, &mut bytes) };
}

fn start_watcher(
    shared: &Arc<CaptureShared>,
    endpoint_id: &str,
) -> Option<crate::watcher::Watcher> {
    #[cfg(feature = "test-hooks")]
    if crate::test_hooks::watcher_disabled() {
        return None;
    }
    let key = crate::watcher::user_key_path(endpoint_id, APO_CONTEXT_GUID)?;
    let epoch = shared.watcher_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    let cb_shared = Arc::clone(shared);
    let mut local = WatchLocal {
        last_heartbeat: None,
        // Whatever an earlier lock left behind is old.
        meters_seen: shared.meters_count.load(Ordering::Acquire),
    };
    crate::watcher::Watcher::spawn(Some(key), move |wake| {
        on_watcher_wake(&cb_shared, &mut local, wake, epoch)
    })
}

// ---- format helpers ----------------------------------------------------------------------------

/// Capture format negotiation. Windows' engine runs its effects in float32 whatever the device
/// records in, so any float32 stream is accepted, also one the effect then passes through
/// (`unsupported_format`): a refusal could cost the user the microphone. Anything else is
/// answered `S_FALSE` with the same rate, channels and mask in float32, which is what the engine
/// converts to, and never with a failure HRESULT.
unsafe fn capture_format_supported(
    opposite: *mut c_void,
    req: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { *out = null_mut() };
    if req.is_null() {
        return E_POINTER;
    }
    let usable = |f: &UNCOMPRESSEDAUDIOFORMAT| {
        f.dwSamplesPerFrame > 0 && f.fFramesPerSecond.is_finite() && f.fFramesPerSecond > 0.0
    };
    let suggest = |f: &UNCOMPRESSEDAUDIOFORMAT| {
        crate::mediatype::new_float_masked(f.dwSamplesPerFrame, f.fFramesPerSecond, f.dwChannelMask)
    };
    let Some(f) = (unsafe { crate::uncompressed(req) }).filter(usable) else {
        unsafe { *out = crate::mediatype::new_float(1, CORE_RATE as f32) };
        return S_FALSE;
    };
    // The effect changes neither the rate nor the number of channels.
    if let Some(other) = unsafe { crate::uncompressed(opposite) }.filter(usable)
        && (other.dwSamplesPerFrame != f.dwSamplesPerFrame
            || (other.fFramesPerSecond - f.fFramesPerSecond).abs() > 0.5)
    {
        unsafe { *out = suggest(&other) };
        return S_FALSE;
    }
    if crate::is_float32(&f) {
        let mt = ManuallyDrop::new(unsafe { IAudioMediaType::from_raw(req) });
        let owned = (*mt).clone();
        unsafe { *out = owned.into_raw() };
        S_OK
    } else {
        unsafe { *out = suggest(&f) };
        S_FALSE
    }
}

fn raw_collection(
    c: &ManuallyDrop<Option<windows::Win32::Media::Audio::IMMDeviceCollection>>,
) -> *mut c_void {
    c.as_ref().map_or(null_mut(), Interface::as_raw)
}

fn device_id(dev: *mut c_void) -> Option<String> {
    if dev.is_null() {
        return None;
    }
    let mut id = PWSTR::null();
    let hr = unsafe { ((*vt::<IMMDevice_Vtbl>(dev)).GetId)(dev, &raw mut id) };
    if hr.is_err() || id.is_null() {
        return None;
    }
    let text = String::from_utf16_lossy(unsafe { id.as_wide() });
    unsafe { CoTaskMemFree(Some(id.0.cast_const().cast())) };
    Some(text)
}

/// Last collection item's endpoint id, validated as an MMDevice id.
unsafe fn last_collection_id(coll: *mut c_void) -> Option<String> {
    if coll.is_null() {
        return None;
    }
    let cv = unsafe { vt::<IMMDeviceCollection_Vtbl>(coll) };
    let mut n: u32 = 0;
    if unsafe { ((*cv).GetCount)(coll, &raw mut n) }.is_err() || n == 0 {
        return None;
    }
    let mut probe: *mut c_void = null_mut();
    if unsafe { ((*cv).Item)(coll, n - 1, &raw mut probe) }.is_err() || probe.is_null() {
        return None;
    }
    let id = device_id(probe);
    unsafe { com_release(probe) };
    id.filter(|text| crate::watcher::user_key_path(text, APO_CONTEXT_GUID).is_some())
}

fn set_reference_id(field: &mut [u16; APO_CAPTURE_REFERENCE_ID_MAX], len: &mut u16, text: &str) {
    let mut n = 0_usize;
    for unit in text.encode_utf16().take(APO_CAPTURE_REFERENCE_ID_MAX) {
        field[n] = unit;
        n += 1;
    }
    *len = n as u16;
}

struct CaptureInit {
    known: bool,
    discovery: bool,
    mode: GUID,
    collection: *mut c_void,
}

unsafe fn classify_init(cb: usize, p: *const u8) -> CaptureInit {
    let unknown = CaptureInit {
        known: false,
        discovery: false,
        mode: GUID::zeroed(),
        collection: null_mut(),
    };
    if cb == 0 || p.is_null() {
        return unknown;
    }
    if cb == size_of::<APOInitSystemEffects3>() {
        let s = unsafe { &*(p as *const APOInitSystemEffects3) };
        CaptureInit {
            known: true,
            discovery: s.InitializeForDiscoveryOnly.as_bool(),
            mode: s.AudioProcessingMode,
            collection: raw_collection(&s.pDeviceCollection),
        }
    } else if cb == size_of::<APOInitSystemEffects2>() {
        let s = unsafe { &*(p as *const APOInitSystemEffects2) };
        CaptureInit {
            known: true,
            discovery: s.InitializeForDiscoveryOnly.as_bool(),
            mode: s.AudioProcessingMode,
            collection: raw_collection(&s.pDeviceCollection),
        }
    } else if cb == size_of::<APOInitSystemEffects>() {
        let s = unsafe { &*(p as *const APOInitSystemEffects) };
        CaptureInit {
            known: true,
            discovery: false,
            mode: MODE_DEFAULT_GUID,
            collection: raw_collection(&s.pDeviceCollection),
        }
    } else {
        unknown
    }
}

/// Choose this object's own endpoint from the collection: the single item whose CrossFX context
/// key exists, else the last item.
unsafe fn capture_devices(nonrt: &mut CaptureNonRt, coll: *mut c_void) {
    if coll.is_null() {
        return;
    }
    let cv = unsafe { vt::<IMMDeviceCollection_Vtbl>(coll) };
    let mut n: u32 = 0;
    if unsafe { ((*cv).GetCount)(coll, &raw mut n) }.is_err() || n == 0 {
        return;
    }
    let mut keyed: Vec<u32> = Vec::new();
    for index in 0..n {
        let mut probe: *mut c_void = null_mut();
        if unsafe { ((*cv).Item)(coll, index, &raw mut probe) }.is_err() || probe.is_null() {
            continue;
        }
        if device_id(probe).is_some_and(|text| crate::user_context_key_exists(&text)) {
            keyed.push(index);
        }
        unsafe { com_release(probe) };
    }
    let chosen = crate::choose_collection_index(&keyed, n);
    let mut dev: *mut c_void = null_mut();
    if unsafe { ((*cv).Item)(coll, chosen, &raw mut dev) }.is_err() || dev.is_null() {
        return;
    }
    let old = nonrt.device;
    nonrt.device = dev;
    if !old.is_null() {
        unsafe { com_release(old) };
    }
    nonrt.id_len = 0;
    if let Some(text) = device_id(dev) {
        let valid = crate::watcher::user_key_path(&text, APO_CONTEXT_GUID).is_some();
        let units: Vec<u16> = text.encode_utf16().take(ID_CAP).collect();
        if valid && !units.is_empty() && units.len() <= ID_CAP {
            nonrt.endpoint_id[..units.len()].copy_from_slice(&units);
            nonrt.id_len = units.len();
        }
    }
    if nonrt.id_len == 0 {
        let dev = nonrt.device;
        nonrt.device = null_mut();
        if !dev.is_null() {
            unsafe { com_release(dev) };
        }
    }
}

// ---- IAudioProcessingObject --------------------------------------------------------------------

unsafe extern "system" fn apo_reset(this: *mut c_void) -> HRESULT {
    crate::guard_hr(|| unsafe {
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_apo));
        let shared = &*apo;
        let Ok(_guard) = shared.core.non_rt.lock() else {
            return E_FAIL;
        };
        // Nothing cached outside the lock; engine state is reset on the next lock's first apply.
        S_OK
    })
}

unsafe extern "system" fn apo_get_latency(this: *mut c_void, p: *mut i64) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if p.is_null() {
            return E_POINTER;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_apo));
        let shared = &(*apo).core;
        if !shared.active.load(Ordering::Acquire) || !shared.locked.load(Ordering::Acquire) {
            *p = 0;
        } else {
            *p = shared.latency_100ns.load(Ordering::Relaxed);
        }
        S_OK
    })
}

unsafe extern "system" fn apo_get_reg_props(
    _t: *mut c_void,
    pp: *mut *mut APO_REG_PROPERTIES,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if pp.is_null() {
            return E_POINTER;
        }
        *pp = null_mut();
        let p = CoTaskMemAlloc(size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        let mut props = APO_REG_PROPERTIES {
            clsid: CLSID_CAPTURE_APO,
            Flags: APO_FLAG_DEFAULT,
            u32MajorVersion: 1,
            u32MinorVersion: 0,
            u32MinInputConnections: 1,
            u32MaxInputConnections: 1,
            u32MinOutputConnections: 1,
            u32MaxOutputConnections: 1,
            u32MaxInstances: u32::MAX,
            u32NumAPOInterfaces: 1,
            iidAPOInterfaceList: [IAudioProcessingObject::IID],
            ..Default::default()
        };
        crate::copy_wide(
            &mut props.szFriendlyName,
            "CrossFX Microphone Audio Processing Object",
        );
        crate::copy_wide(&mut props.szCopyrightInfo, "AGPL-3.0-or-later");
        p.write(props);
        *pp = p;
        S_OK
    })
}

unsafe extern "system" fn apo_initialize(this: *mut c_void, cb: u32, p: *const u8) -> HRESULT {
    crate::guard_hr(|| unsafe {
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_apo));
        let shared = &*apo;
        let Ok(mut nonrt) = shared.core.non_rt.lock() else {
            return E_FAIL;
        };
        if nonrt.initialized {
            return APOERR_ALREADY_INITIALIZED;
        }
        let d = classify_init(cb as usize, p);
        let mode_u128 = d.mode.to_u128();
        let processing_mode = d.known && !d.discovery && mic_apo_processes(mode_u128, MIC_APO);
        let mode_code = if d.mode == GUID::zeroed() || d.mode == MODE_DEFAULT_GUID {
            0
        } else if d.mode.to_u128() == crossfx_core::apo::MODE_COMMUNICATIONS_U128 {
            1
        } else if d.mode.to_u128() == crossfx_core::apo::MODE_RAW_U128 {
            APO_CAPTURE_MODE_RAW
        } else {
            2
        };
        nonrt.initialized = true;
        nonrt.discovery_only = d.discovery;
        nonrt.processing_mode = processing_mode;
        nonrt.mode_code = mode_code;
        capture_devices(&mut nonrt, d.collection);
        let has_device = !nonrt.device.is_null();
        drop(nonrt);
        shared
            .core
            .processing_mode
            .store(processing_mode, Ordering::Release);
        shared.core.has_device.store(has_device, Ordering::Release);
        shared
            .core
            .active
            .store(processing_mode && has_device, Ordering::Release);
        S_OK
    })
}

unsafe extern "system" fn apo_is_in_fmt(
    _t: *mut c_void,
    opp: *mut c_void,
    req: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    crate::guard_hr(|| unsafe { capture_format_supported(opp, req, out) })
}

unsafe extern "system" fn apo_is_out_fmt(
    _t: *mut c_void,
    opp: *mut c_void,
    req: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    crate::guard_hr(|| unsafe { capture_format_supported(opp, req, out) })
}

unsafe extern "system" fn apo_in_chan(this: *mut c_void, p: *mut u32) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if p.is_null() {
            return E_POINTER;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_apo));
        let shared = &*apo;
        *p = shared.core.channels.load(Ordering::Relaxed);
        S_OK
    })
}

// ---- IAudioProcessingObjectConfiguration -------------------------------------------------------

unsafe extern "system" fn cfg_lock(
    this: *mut c_void,
    n_in: u32,
    pp_in: *const *const APO_CONNECTION_DESCRIPTOR,
    n_out: u32,
    pp_out: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if n_in != 1 || n_out != 1 {
            return APOERR_NUM_CONNECTIONS_INVALID;
        }
        if pp_in.is_null() || pp_out.is_null() {
            return E_POINTER;
        }
        if (*pp_in).is_null() || (*pp_out).is_null() {
            return E_POINTER;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_cfg));
        let core_arc = (*apo).core.clone();
        let shared = &*core_arc;
        // A watcher left from an unbalanced Lock is stopped outside the lock (its thread takes it).
        let stale = {
            let mut slot = match shared.watcher.lock() {
                Ok(slot) => slot,
                Err(_) => return E_FAIL,
            };
            let watcher = slot.take();
            if watcher.is_some() {
                shared.watcher_epoch.fetch_add(1, Ordering::AcqRel);
            }
            watcher
        };
        drop(stale);

        let input = &**pp_in;
        let output = &**pp_out;
        let raw_in = input.pFormat.as_ref().map_or(null_mut(), Interface::as_raw);
        let raw_out = output
            .pFormat
            .as_ref()
            .map_or(null_mut(), Interface::as_raw);
        let Some(f_in) = crate::uncompressed(raw_in) else {
            return E_INVALIDARG;
        };
        let Some(f_out) = crate::uncompressed(raw_out) else {
            return E_INVALIDARG;
        };
        if !crate::is_float32(&f_in) || !crate::is_float32(&f_out) {
            return APOERR_FORMAT_NOT_SUPPORTED;
        }
        if f_in.dwSamplesPerFrame != f_out.dwSamplesPerFrame
            || (f_in.fFramesPerSecond - f_out.fFramesPerSecond).abs() > 0.5
        {
            return APOERR_FORMAT_NOT_SUPPORTED;
        }
        let mut nonrt = match shared.non_rt.lock() {
            Ok(nonrt) => nonrt,
            Err(_) => return E_FAIL,
        };
        let processing_mode = shared.processing_mode.load(Ordering::Acquire)
            && shared.has_device.load(Ordering::Acquire);
        let rate = f_in.fFramesPerSecond;
        let channels = f_in.dwSamplesPerFrame;
        shared.channels.store(channels, Ordering::Relaxed);
        shared
            .sample_rate
            .store(rate.round().max(0.0) as u32, Ordering::Relaxed);
        let serial = LOCK_SERIAL.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        shared.lock_serial.store(serial, Ordering::Relaxed);
        nonrt.unsupported_format = false;
        nonrt.out_of_memory = false;
        nonrt.locked_engaged_at_lock = false;
        nonrt.ref_bad = false;
        nonrt.raw_blob = None;
        nonrt.last_published = None;
        nonrt.applied_major = 0;
        nonrt.applied_minor = 0;
        shared.last_generation.store(0, Ordering::Relaxed);
        shared.last_engaged.store(false, Ordering::Relaxed);
        shared.lease_budget.store(0, Ordering::Relaxed);
        shared.latency_100ns.store(0, Ordering::Relaxed);
        shared.processed_frames.store(0, Ordering::Relaxed);
        shared.echo_cancel_on.store(false, Ordering::Relaxed);
        shared.echo_verdict.store(0, Ordering::Relaxed);
        shared.cap_held.store(false, Ordering::Relaxed);

        let in_scope = rate.is_finite()
            && (MIN_RATE..=MAX_RATE).contains(&rate)
            && capture_channels_in_scope(channels);
        let mut locked_engaged = false;
        if processing_mode {
            if let Some(ring) = unsafe { (*shared.ref_ring.get()).as_ref() } {
                ring.clear_pending();
            }
            let rate_r = rate.round().max(0.0) as u32;
            refresh_from_device(shared, &mut nonrt);
            let effective = nonrt.last_published;
            locked_engaged = in_scope && effective.is_some_and(|b| b.engaged && b.params.power);
            if in_scope && locked_engaged {
                if unsafe { (*shared.shell.get()).is_none() } {
                    match CaptureShell::try_new() {
                        Ok(shell) => unsafe {
                            *shared.shell.get() = Some(shell);
                        },
                        Err(()) => nonrt.out_of_memory = true,
                    }
                }
                if nonrt.out_of_memory {
                    locked_engaged = false;
                } else {
                    let ref_info = if unsafe { (*shared.ref_ring.get()).is_some() } {
                        match nonrt.ref_format {
                            Some((float32, r_rate, r_ch)) => (true, float32, r_rate, r_ch),
                            None => (true, false, 0, 1),
                        }
                    } else {
                        (false, false, 0, 1)
                    };
                    let info = unsafe {
                        match (*shared.shell.get()).as_mut() {
                            Some(shell) => {
                                shell.expect_reference(nonrt.mode_code != APO_CAPTURE_MODE_RAW);
                                shell.lock_format(
                                    rate,
                                    channels as usize,
                                    voice_mask(&nonrt, channels, f_in.dwChannelMask),
                                    processing_mode,
                                    locked_engaged,
                                    effective.as_ref(),
                                    ref_info,
                                )
                            }
                            None => crossfx_capture_lock_default(),
                        }
                    };
                    if info.out_of_memory {
                        nonrt.out_of_memory = true;
                        nonrt.locked_engaged_at_lock = false;
                        locked_engaged = false;
                    } else if info.unsupported_format {
                        nonrt.unsupported_format = true;
                        nonrt.locked_engaged_at_lock = false;
                        locked_engaged = false;
                    } else {
                        nonrt.locked_engaged_at_lock = info.locked_engaged;
                        let ref_bad = info.locked_engaged
                            && matches!(
                                unsafe { (*shared.shell.get()).as_ref() },
                                Some(shell) if shell.reference_bad()
                            );
                        nonrt.ref_bad = ref_bad;
                        let latency_100ns = if info.locked_engaged && rate_r > 0 {
                            (info.latency_frames as f64 * 10_000_000.0 / f64::from(rate_r)).round()
                                as i64
                        } else {
                            0
                        };
                        shared.latency_100ns.store(latency_100ns, Ordering::Relaxed);
                        // A wrong-format reference leaves the canceller bypassed: the first
                        // heartbeat (written just below) must not claim echo cancellation or
                        // the presence cap is held.
                        let cancels = info.locked_engaged
                            && unsafe { (*shared.shell.get()).as_ref() }
                                .is_some_and(CaptureShell::can_cancel);
                        let echo_cancel = effective.is_some_and(|b| b.echo_cancel) && cancels;
                        shared.echo_cancel_on.store(echo_cancel, Ordering::Relaxed);
                        shared.cap_held.store(cancels, Ordering::Relaxed);
                        locked_engaged = info.locked_engaged;
                    }
                }
            } else if !in_scope {
                nonrt.unsupported_format = true;
                // Mark shell state not engaged if it exists (next lock reconfigures).
                if let Some(shell) = unsafe { (*shared.shell.get()).as_mut() } {
                    shell.note_unlocked();
                }
            }
        }
        shared.locked.store(true, Ordering::Release);
        if processing_mode {
            write_heartbeat(shared, &nonrt);
            let id = String::from_utf16_lossy(shared.id(&nonrt));
            let watcher = start_watcher(&core_arc, &id);
            if let Ok(mut slot) = shared.watcher.lock() {
                *slot = watcher;
            }
        }
        drop(nonrt);
        let _ = locked_engaged;
        S_OK
    })
}

/// `PKEY_AudioEndpoint_JackSubType`: what kind of device the endpoint is, as a GUID's text.
static JACK_SUBTYPE_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x1DA5_D803_D492_4EDD_8C23_E0C0_FFEE_7F0E),
    pid: 8,
};
/// `KSNODETYPE_MICROPHONE_ARRAY`.
const MICROPHONE_ARRAY: &str = "{DFF21BE5-F70F-11D0-B917-00A0C9223196}";

/// The channel mask the voice is chosen by. The channels of a microphone array without a mask
/// are the same voice from places a few centimetres apart, not a left and a right one: the first
/// of them is taken alone.
unsafe fn voice_mask(nonrt: &CaptureNonRt, channels: u32, mask: u32) -> u32 {
    if channels > 2 && mask == 0 && unsafe { is_microphone_array(nonrt.device) } {
        crate::capture_shell::FRONT_CENTER
    } else {
        mask
    }
}

unsafe fn is_microphone_array(device: *mut c_void) -> bool {
    if device.is_null() {
        return false;
    }
    let mut store: *mut c_void = null_mut();
    let hr = unsafe {
        ((*vt::<IMMDevice_Vtbl>(device)).OpenPropertyStore)(device, STGM_READ, &raw mut store)
    };
    if hr.is_err() || store.is_null() {
        return false;
    }
    let mut pv = ManuallyDrop::new(PROPVARIANT::default());
    let hr = unsafe {
        ((*vt::<IPropertyStore_Vtbl>(store)).GetValue)(
            store,
            &raw const JACK_SUBTYPE_KEY,
            &raw mut *pv,
        )
    };
    let mut array = false;
    if hr.is_ok() {
        let inner = unsafe { &*pv.Anonymous.Anonymous };
        if inner.vt == VT_LPWSTR {
            let text = unsafe { inner.Anonymous.pwszVal };
            if !text.is_null() {
                let text = String::from_utf16_lossy(unsafe { text.as_wide() });
                array = text.eq_ignore_ascii_case(MICROPHONE_ARRAY);
            }
        }
        let _ = unsafe { PropVariantClear(&raw mut *pv) };
    }
    unsafe { com_release(store) };
    array
}

fn crossfx_capture_lock_default() -> crate::capture_shell::LockInfo {
    crate::capture_shell::LockInfo {
        out_of_memory: true,
        ..Default::default()
    }
}

unsafe extern "system" fn cfg_unlock(this: *mut c_void) -> HRESULT {
    crate::guard_hr(|| unsafe {
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_cfg));
        let core_arc = (*apo).core.clone();
        let shared = &*core_arc;
        let watcher = {
            let mut slot = match shared.watcher.lock() {
                Ok(slot) => slot,
                Err(_) => return E_FAIL,
            };
            let Ok(mut nonrt) = shared.non_rt.lock() else {
                return E_FAIL;
            };
            let was_processing = shared.processing_mode.load(Ordering::Acquire);
            shared.locked.store(false, Ordering::Release);
            shared.last_engaged.store(false, Ordering::Relaxed);
            shared.lease_budget.store(0, Ordering::Relaxed);
            shared.latency_100ns.store(0, Ordering::Relaxed);
            if let Some(shell) = (*shared.shell.get()).as_mut() {
                shell.note_unlocked();
            }
            shared.cap_held.store(false, Ordering::Relaxed);
            shared.echo_verdict.store(0, Ordering::Relaxed);
            if was_processing && !nonrt.device.is_null() {
                nonrt.raw_blob = None;
                nonrt.last_published = None;
                nonrt.locked_engaged_at_lock = false;
                shared.echo_cancel_on.store(false, Ordering::Relaxed);
                write_heartbeat(shared, &nonrt);
            }
            let watcher = slot.take();
            if watcher.is_some() {
                shared.watcher_epoch.fetch_add(1, Ordering::AcqRel);
            }
            watcher
        };
        drop(watcher);
        S_OK
    })
}

// ---- IAudioProcessingObjectRT (REAL TIME) ------------------------------------------------------

fn qpc_now_seconds(shared: &CaptureShared) -> f64 {
    #[cfg(feature = "test-hooks")]
    if let Some(seconds) = crate::test_hooks::fake_qpc_seconds() {
        return seconds;
    }
    let mut counter: i64 = 0;
    // SAFETY: user-mode query through KUSER_SHARED_DATA; never a kernel transition.
    let _ = unsafe { QueryPerformanceCounter(&raw mut counter) };
    qpc_ticks_to_seconds(
        counter.max(0) as u64,
        shared.qpc_freq.load(Ordering::Relaxed),
    )
}

/// Convert a `QueryPerformanceCounter` tick count to seconds using `QueryPerformanceFrequency`.
/// `APO_CONNECTION_PROPERTY_V2::u64QPCTime` is documented as a QPC time stamp (not a fixed
/// 100 ns value): on Windows QPC usually runs at 10 MHz, so this equals the old `* 1e-7` there,
/// while a machine with another QPC frequency is converted correctly. Pure so tests can pin a
/// non-10 MHz frequency.
fn qpc_ticks_to_seconds(ticks: u64, freq: u64) -> f64 {
    ticks as f64 / freq.max(1) as f64
}

unsafe extern "system" fn rt_process(
    this: *mut c_void,
    n_in: u32,
    pp_in: *const *const APO_CONNECTION_PROPERTY,
    n_out: u32,
    pp_out: *mut *mut APO_CONNECTION_PROPERTY,
) {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        process_body(this, n_in, pp_in, n_out, pp_out);
    }));
    if r.is_err() {
        unsafe { bypass_copy(this, n_in, pp_in, n_out, pp_out) };
    }
}

unsafe extern "system" fn rt_calc_in(_t: *mut c_void, n: u32) -> u32 {
    n
}

unsafe extern "system" fn rt_calc_out(_t: *mut c_void, n: u32) -> u32 {
    n
}

unsafe fn bypass_copy(
    this: *mut c_void,
    n_in: u32,
    pp_in: *const *const APO_CONNECTION_PROPERTY,
    n_out: u32,
    pp_out: *mut *mut APO_CONNECTION_PROPERTY,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if n_in != 1 || n_out != 1 || pp_in.is_null() || pp_out.is_null() {
            return;
        }
        if (*pp_in).is_null() || (*pp_out).is_null() {
            return;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_rt));
        let shared = &(*apo).core;
        let channels = shared.channels.load(Ordering::Relaxed) as usize;
        let input = &**pp_in;
        let output = &mut **pp_out;
        let frames = input.u32ValidFrameCount;
        output.u32ValidFrameCount = frames;
        let silent = input.u32BufferFlags == BUFFER_SILENT || input.pBuffer == 0;
        let Some(samples) = (frames as usize).checked_mul(channels) else {
            output.u32BufferFlags = input.u32BufferFlags;
            return;
        };
        let dst = output.pBuffer as *mut f32;
        if dst.is_null() {
            output.u32BufferFlags = input.u32BufferFlags;
            return;
        }
        if silent {
            core::slice::from_raw_parts_mut(dst, samples).fill(0.0);
            output.u32BufferFlags = BUFFER_SILENT;
        } else {
            let src = input.pBuffer as *const f32;
            if !src.is_null() && samples != 0 && !std::ptr::eq(src, dst) {
                core::ptr::copy(src, dst, samples);
            }
            output.u32BufferFlags = BUFFER_VALID;
        }
    }));
}

unsafe fn process_body(
    this: *mut c_void,
    n_in: u32,
    pp_in: *const *const APO_CONNECTION_PROPERTY,
    n_out: u32,
    pp_out: *mut *mut APO_CONNECTION_PROPERTY,
) {
    if n_in != 1 || n_out != 1 || pp_in.is_null() || pp_out.is_null() {
        return;
    }
    if unsafe { (*pp_in).is_null() || (*pp_out).is_null() } {
        return;
    }
    let apo = unsafe { CaptureApo::base(this, offset_of!(CaptureApo, vtbl_rt)) };
    let shared = unsafe { &(*apo).core };
    #[cfg(feature = "test-hooks")]
    if crate::test_hooks::take_fault_arm() {
        panic!("crossfx-apo capture: test-hooks induced fault");
    }
    let input = unsafe { &**pp_in };
    let output = unsafe { &mut **pp_out };
    let frames = input.u32ValidFrameCount;
    let channels = shared.channels.load(Ordering::Relaxed) as usize;
    shared
        .frames_total
        .fetch_add(u64::from(frames), Ordering::Relaxed);
    output.u32ValidFrameCount = frames;
    let Some(samples) = (frames as usize).checked_mul(channels) else {
        output.u32BufferFlags = input.u32BufferFlags;
        return;
    };
    if samples == 0 {
        output.u32BufferFlags = input.u32BufferFlags;
        return;
    }
    let dst = output.pBuffer as *mut f32;
    if dst.is_null() {
        output.u32BufferFlags = input.u32BufferFlags;
        return;
    }
    let src = input.pBuffer as *const f32;
    let silent_in = input.u32BufferFlags == BUFFER_SILENT || src.is_null();

    let engaged = shared.locked.load(Ordering::Acquire)
        && shared.active.load(Ordering::Acquire)
        && unsafe { (*shared.shell.get()).as_ref() }.is_some_and(CaptureShell::locked_engaged);
    if !engaged {
        if silent_in {
            unsafe { core::slice::from_raw_parts_mut(dst, samples).fill(0.0) };
            output.u32BufferFlags = BUFFER_SILENT;
        } else {
            if !std::ptr::eq(src, dst) {
                unsafe { core::ptr::copy(src, dst, samples) };
            }
            output.u32BufferFlags = BUFFER_VALID;
        }
        return;
    }

    let now = qpc_now_seconds(shared);
    let qpc_freq = shared.qpc_freq.load(Ordering::Relaxed);
    // SAFETY: Windows' property, valid for this call and of the length its signature says.
    let stamp = unsafe { qpc_stamp(*pp_in) };
    if let Some(shell) = unsafe { (*shared.shell.get()).as_mut() } {
        let first = stamp.map(|ticks| qpc_ticks_to_seconds(ticks, qpc_freq));
        shell.begin_block(now, first, frames as usize);
    }
    // Drain the reference packet ring into the FarFifo.
    if let Some(ring) = unsafe { (*shared.ref_ring.get()).as_ref() } {
        // A backlog belongs to no microphone frame any more. The full ring kept its oldest
        // packets, and their stamps, true but long past, would look like ones not to rely on.
        if ring.is_backlogged() {
            ring.clear_pending();
        }
        ring.drain(|pkt_frames, _silent, stamp, bytes| {
            let recorded = stamp.map(|s| qpc_ticks_to_seconds(s, qpc_freq));
            if let Some(shell) = unsafe { (*shared.shell.get()).as_mut() } {
                let samples_opt = if bytes.is_some() { bytes } else { None };
                shell.arrived_far(now, recorded, pkt_frames, samples_opt);
            }
        });
    }
    let blob = unsafe { *(*shared.tb_out.get()).read() };
    let mut any_nonzero = false;
    let mut done = 0_usize;
    let total_frames = frames as usize;
    let most_frames = unsafe { (*shared.shell.get()).as_ref() }
        .map_or(MAX_QUANTUM_FRAMES, CaptureShell::most_frames);
    while done < total_frames {
        let chunk = (total_frames - done).min(most_frames);
        let in_ptr = if silent_in {
            core::ptr::null()
        } else {
            unsafe { src.add(done * channels) }
        };
        let out_ptr = unsafe { dst.add(done * channels) };
        if let Some(shell) = unsafe { (*shared.shell.get()).as_mut() } {
            let nz = unsafe { shell.process_raw(in_ptr, out_ptr, chunk, silent_in, &blob, now) };
            any_nonzero |= nz;
            shared
                .processed_frames
                .store(shell.processed_frames(), Ordering::Relaxed);
            shared
                .lease_budget
                .store(shell.budget_left(), Ordering::Relaxed);
            shared
                .echo_cancel_on
                .store(shell.echo_cancel_on(), Ordering::Relaxed);
            shared
                .echo_verdict
                .store(shell.echo_verdict() as u32, Ordering::Relaxed);
            shared.cap_held.store(shell.cap_held(), Ordering::Relaxed);
        }
        done += chunk;
    }
    if blob.meters
        && let Some(meters) = unsafe { (*shared.shell.get()).as_ref() }.and_then(|s| s.meters())
    {
        // SAFETY: `APOProcess` is the buffer's one writer. A swap: no allocation, no lock.
        unsafe { (*shared.meters_in.get()).write(meters) };
        shared.meters_count.fetch_add(1, Ordering::Release);
    }
    if silent_in {
        output.u32BufferFlags = if any_nonzero {
            BUFFER_VALID
        } else {
            BUFFER_SILENT
        };
    } else {
        output.u32BufferFlags = BUFFER_VALID;
    }
}

// ---- IAudioSystemEffects2/3 --------------------------------------------------------------------

unsafe extern "system" fn fx2_get_effects(
    _this: *mut c_void,
    pp: *mut *mut GUID,
    pc: *mut u32,
    _e: HANDLE,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if pp.is_null() || pc.is_null() {
            return E_POINTER;
        }
        *pp = null_mut();
        *pc = 0;
        let p = CoTaskMemAlloc(size_of::<GUID>()) as *mut GUID;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        p.write(DISCOVERY_GUID);
        *pp = p;
        *pc = 1;
        S_OK
    })
}

unsafe extern "system" fn fx3_get_controllable(
    _this: *mut c_void,
    eff: *mut *mut AUDIO_SYSTEMEFFECT,
    n: *mut u32,
    _e: HANDLE,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if eff.is_null() || n.is_null() {
            return E_POINTER;
        }
        *eff = null_mut();
        *n = 0;
        let p = CoTaskMemAlloc(size_of::<AUDIO_SYSTEMEFFECT>()) as *mut AUDIO_SYSTEMEFFECT;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        p.write(AUDIO_SYSTEMEFFECT {
            id: DISCOVERY_GUID,
            canSetState: BOOL(0),
            state: AUDIO_SYSTEMEFFECT_STATE_ON,
        });
        *eff = p;
        *n = 1;
        S_OK
    })
}

unsafe extern "system" fn fx3_set_state(
    _t: *mut c_void,
    _id: GUID,
    _s: AUDIO_SYSTEMEFFECT_STATE,
) -> HRESULT {
    E_INVALIDARG
}

// ---- IAudioProcessingObjectNotifications -------------------------------------------------------

unsafe extern "system" fn notif_reg_info(
    this: *mut c_void,
    pp: *mut *mut APO_NOTIFICATION_DESCRIPTOR,
    count: *mut u32,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if pp.is_null() || count.is_null() {
            return E_POINTER;
        }
        *pp = null_mut();
        *count = 0;
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_notif));
        let shared = &(*apo).core;
        let Ok(nonrt) = shared.non_rt.lock() else {
            return E_FAIL;
        };
        let dev = nonrt.device;
        if dev.is_null() {
            return E_FAIL;
        }
        let p = CoTaskMemAlloc(size_of::<APO_NOTIFICATION_DESCRIPTOR>())
            as *mut APO_NOTIFICATION_DESCRIPTOR;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        com_add_ref(dev);
        let mut d = APO_NOTIFICATION_DESCRIPTOR {
            r#type: APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE,
            ..Default::default()
        };
        d.Anonymous.audioSystemEffectsPropertyChange = ManuallyDrop::new(
            AUDIO_SYSTEMEFFECTS_PROPERTY_CHANGE_APO_NOTIFICATION_DESCRIPTOR {
                device: ManuallyDrop::new(Some(windows::Win32::Media::Audio::IMMDevice::from_raw(
                    dev,
                ))),
                propertyStoreContext: CONTEXT_GUID,
            },
        );
        p.write(d);
        *pp = p;
        *count = 1;
        S_OK
    })
}

unsafe fn same_endpoint(shared: &CaptureShared, nonrt: &CaptureNonRt, other: *mut c_void) -> bool {
    let dev = nonrt.device;
    if other.is_null() || dev.is_null() {
        return false;
    }
    if other == dev {
        return true;
    }
    let mine = shared.id(nonrt);
    if mine.is_empty() {
        return false;
    }
    device_id(other).is_some_and(|text| text.encode_utf16().eq(mine.iter().copied()))
}

unsafe extern "system" fn notif_handle(this: *mut c_void, notif: *const APO_NOTIFICATION) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if notif.is_null()
            || (*notif).r#type != APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE
        {
            return;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_notif));
        let shared = &(*apo).core;
        let Ok(mut nonrt) = shared.non_rt.lock() else {
            return;
        };
        if !shared.locked.load(Ordering::Acquire) || nonrt.discovery_only || nonrt.device.is_null()
        {
            return;
        }
        // An object of another mode only passes sound through, and has no heartbeat of its own:
        // it would write over the one of the object that processes.
        if !shared.processing_mode.load(Ordering::Acquire) {
            return;
        }
        let n = &*(*notif).Anonymous.audioSystemEffectsPropertyChange;
        if n.propertyStoreContext != CONTEXT_GUID {
            return;
        }
        if n.propertyStoreType == AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_VOLATILE {
            return;
        }
        if n.propertyStoreType != AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER {
            return;
        }
        let endpoint = n.endpoint.as_ref().map_or(null_mut(), Interface::as_raw);
        if !same_endpoint(shared, &nonrt, endpoint) {
            return;
        }
        refresh_from_device(shared, &mut nonrt);
        write_heartbeat(shared, &nonrt);
    }));
}

// ---- AEC interfaces (capture object only) ------------------------------------------------------

unsafe extern "system" fn aec2_desired_reference_properties(
    _this: *mut c_void,
    properties: *mut u32,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if properties.is_null() {
            return E_POINTER;
        }
        // APO_REFERENCE_STREAM_PROPERTIES_POST_VOLUME_LOOPBACK = 0x1 (E1b-AEC M3: Windows may
        // grant NONE; tolerate whatever it grants).
        *properties = 1;
        S_OK
    })
}

// ---- IApoAuxiliaryInputConfiguration / RT -----------------------------------------------------

unsafe extern "system" fn aux_add(
    this: *mut c_void,
    input_id: u32,
    cb_data_size: u32,
    p_by_data: *const u8,
    p_input_connection: *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_aux));
        let shared = &(*apo).core;
        if p_input_connection.is_null() {
            return E_POINTER;
        }
        if shared.locked.load(Ordering::Acquire) {
            return APOERR_APO_LOCKED;
        }
        // The caller's descriptor is read unaligned: only the COM contract that it points to a
        // valid descriptor is assumed, not any stronger alignment of the pointer value.
        let desc = core::ptr::read_unaligned(p_input_connection);
        let raw_fmt = desc.pFormat.as_ref().map_or(null_mut(), Interface::as_raw);
        let Some(f) = crate::uncompressed(raw_fmt) else {
            return APOERR_FORMAT_NOT_SUPPORTED;
        };
        if f.dwSamplesPerFrame == 0 || f.dwSamplesPerFrame > 8 {
            return E_INVALIDARG;
        }
        if desc.u32MaxFrameCount == 0 || desc.u32MaxFrameCount > 65_536 {
            return E_INVALIDARG;
        }
        // `AcceptInput` copies four bytes a sample: a shorter sample would be read past the end
        // of Windows' buffer. We ask for float32, so nothing else is expected.
        if !crate::is_float32(&f) {
            return APOERR_FORMAT_NOT_SUPPORTED;
        }
        let Ok(ring) =
            RefRing::try_new(desc.u32MaxFrameCount as usize, f.dwSamplesPerFrame as usize)
        else {
            return E_OUTOFMEMORY;
        };
        let mut nonrt = match shared.non_rt.lock() {
            Ok(nonrt) => nonrt,
            Err(_) => return E_FAIL,
        };
        if nonrt.aux_active {
            return APOERR_ALREADY_INITIALIZED;
        }
        // SAFETY: unlocked, so no RT thread touches the ring slot.
        unsafe {
            if let Some(old) = (*shared.ref_ring.get()).take() {
                drop(old);
            }
            *shared.ref_ring.get() = Some(ring);
        }
        nonrt.aux_id = input_id;
        nonrt.aux_active = true;
        let rate = if f.fFramesPerSecond.is_finite() && f.fFramesPerSecond > 0.0 {
            f.fFramesPerSecond.round().max(1.0) as u32
        } else {
            0
        };
        let ch = f.dwSamplesPerFrame as usize;
        nonrt.ref_format = Some((crate::is_float32(&f), rate, ch));
        shared.aux_id.store(input_id, Ordering::Relaxed);
        shared.ref_rate.store(rate, Ordering::Relaxed);
        shared
            .ref_channels
            .store(ch.min(u32::MAX as usize) as u32, Ordering::Relaxed);
        shared.ref_packets.store(0, Ordering::Relaxed);
        nonrt.reference_len = 0;
        if !p_by_data.is_null() && (cb_data_size as usize) >= size_of::<APOInitSystemEffects3>() {
            // Windows passes an `APOInitSystemEffects3` (newer builds may put the stream's
            // properties after it) whose collection ends with the device the reference is taken
            // from. The buffer is not guaranteed to be aligned for it;
            // read it unaligned after the size check (the COM pointers inside stay valid, and
            // stay the caller's: every one of them is a `ManuallyDrop`).
            let init = core::ptr::read_unaligned(p_by_data.cast::<APOInitSystemEffects3>());
            let coll = raw_collection(&init.pDeviceCollection);
            if let Some(id) = last_collection_id(coll) {
                let CaptureNonRt {
                    reference_id,
                    reference_len,
                    ..
                } = &mut *nonrt;
                set_reference_id(reference_id, reference_len, &id);
            }
        }
        S_OK
    })
}

unsafe extern "system" fn aux_remove(this: *mut c_void, input_id: u32) -> HRESULT {
    crate::guard_hr(|| unsafe {
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_aux));
        let shared = &(*apo).core;
        if shared.locked.load(Ordering::Acquire) {
            return APOERR_APO_LOCKED;
        }
        let Ok(mut nonrt) = shared.non_rt.lock() else {
            return E_FAIL;
        };
        if !nonrt.aux_active || nonrt.aux_id != input_id {
            return APOERR_INVALID_INPUTID;
        }
        // SAFETY: unlocked, so no RT thread touches the ring slot.
        unsafe {
            if let Some(old) = (*shared.ref_ring.get()).take() {
                drop(old);
            }
        }
        nonrt.aux_id = 0;
        nonrt.aux_active = false;
        nonrt.ref_format = None;
        nonrt.reference_len = 0;
        shared.aux_id.store(0, Ordering::Relaxed);
        shared.ref_rate.store(0, Ordering::Relaxed);
        shared.ref_channels.store(0, Ordering::Relaxed);
        S_OK
    })
}

unsafe extern "system" fn aux_is_input_format_supported(
    _this: *mut c_void,
    _requested: *mut c_void,
    supported: *mut *mut c_void,
) -> HRESULT {
    crate::guard_hr(|| unsafe {
        if supported.is_null() {
            return E_POINTER;
        }
        *supported = null_mut();
        // The canceller runs at 48 kHz whatever the microphone's rate, which is not even known
        // yet: Windows adds the reference before it locks the microphone's format.
        *supported = crate::mediatype::new_float(1, CORE_RATE as f32);
        S_FALSE
    })
}

unsafe extern "system" fn auxrt_accept_input(
    this: *mut c_void,
    input_id: u32,
    connection: *const APO_CONNECTION_PROPERTY,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if connection.is_null() {
            return;
        }
        let apo = CaptureApo::base(this, offset_of!(CaptureApo, vtbl_auxrt));
        let shared = &(*apo).core;
        if !shared.locked.load(Ordering::Acquire) {
            return;
        }
        if shared.aux_id.load(Ordering::Relaxed) != input_id {
            return;
        }
        // `connection` is typed as v1 but may point to an `APO_CONNECTION_PROPERTY_V2` (ACP2);
        // read both the base property and the QPC arm unaligned so a caller's pointer alignment
        // never becomes undefined behavior.
        let prop = core::ptr::read_unaligned(connection);
        let frames = prop.u32ValidFrameCount as usize;
        if frames == 0 {
            return;
        }
        let stamp = qpc_stamp(connection);
        let silent = prop.u32BufferFlags == BUFFER_SILENT;
        let src = prop.pBuffer as *const u8;
        if !silent && src.is_null() {
            return;
        }
        if let Some(ring) = (*shared.ref_ring.get()).as_ref()
            && ring.offer(frames, silent, stamp.is_some(), stamp.unwrap_or(0), src)
        {
            shared.ref_packets.fetch_add(1, Ordering::Relaxed);
        }
    }));
}

// ---- vtable statics ----------------------------------------------------------------------------

static VT_APO: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_apo) }>(),
    Reset: apo_reset,
    GetLatency: apo_get_latency,
    GetRegistrationProperties: apo_get_reg_props,
    Initialize: apo_initialize,
    IsInputFormatSupported: apo_is_in_fmt,
    IsOutputFormatSupported: apo_is_out_fmt,
    GetInputChannelCount: apo_in_chan,
};

static VT_RT: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_rt) }>(),
    APOProcess: rt_process,
    CalcInputFrames: rt_calc_in,
    CalcOutputFrames: rt_calc_out,
};

static VT_CFG: IAudioProcessingObjectConfiguration_Vtbl =
    IAudioProcessingObjectConfiguration_Vtbl {
        base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_cfg) }>(),
        LockForProcess: cfg_lock,
        UnlockForProcess: cfg_unlock,
    };

static VT_FX3: IAudioSystemEffects3_Vtbl = IAudioSystemEffects3_Vtbl {
    base__: IAudioSystemEffects2_Vtbl {
        base__: IAudioSystemEffects_Vtbl {
            base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_fx3) }>(),
        },
        GetEffectsList: fx2_get_effects,
    },
    GetControllableSystemEffectsList: fx3_get_controllable,
    SetAudioSystemEffectState: fx3_set_state,
};

static VT_NOTIF: IAudioProcessingObjectNotifications_Vtbl =
    IAudioProcessingObjectNotifications_Vtbl {
        base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_notif) }>(),
        GetApoNotificationRegistrationInfo: notif_reg_info,
        HandleNotification: notif_handle,
    };

static VT_AEC: IApoAcousticEchoCancellation2_Vtbl = IApoAcousticEchoCancellation2_Vtbl {
    base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_aec) }>(),
    GetDesiredReferenceStreamProperties: aec2_desired_reference_properties,
};

static VT_AUX: IApoAuxiliaryInputConfiguration_Vtbl = IApoAuxiliaryInputConfiguration_Vtbl {
    base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_aux) }>(),
    AddAuxiliaryInput: aux_add,
    RemoveAuxiliaryInput: aux_remove,
    IsInputFormatSupported: aux_is_input_format_supported,
};

static VT_AUXRT: IApoAuxiliaryInputRT_Vtbl = IApoAuxiliaryInputRT_Vtbl {
    base__: deleg_unknown::<{ offset_of!(CaptureApo, vtbl_auxrt) }>(),
    AcceptInput: auxrt_accept_input,
};

static VT_INNER: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: inner_qi,
    AddRef: inner_add_ref,
    Release: inner_release,
};

const _: () = assert!(APO_CAPTURE_REFERENCE_ID_MAX == 260);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_ring_drops_an_oversized_packet_whole_and_counts_it() {
        let ring = RefRing::try_new(2, 1).expect("ring");
        let four = [1.0_f32, 2.0, 3.0, 4.0];
        // 4 frames on a 2-frame ring: dropped whole, never truncated to 2 frames.
        assert!(!unsafe { ring.offer(4, false, true, 100, four.as_ptr().cast::<u8>()) });
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 1);
        assert_eq!(ring.packets.load(Ordering::Relaxed), 0);
        let mut seen = 0_usize;
        ring.drain(|_, _, _, _| seen += 1);
        assert_eq!(seen, 0, "an oversized packet leaves no truncated slot");
        // Exact-size packets still pass and drain unchanged.
        let two = [5.0_f32, 6.0];
        assert!(unsafe { ring.offer(2, false, true, 200, two.as_ptr().cast::<u8>()) });
        assert_eq!(ring.packets.load(Ordering::Relaxed), 1);
        ring.drain(|frames, silent, stamp, data| {
            assert_eq!(frames, 2);
            assert!(!silent);
            assert_eq!(stamp, Some(200));
            assert_eq!(data.expect("bytes").len(), 2 * 4);
        });
        // Zero-frame packets are ignored.
        assert!(!unsafe { ring.offer(0, false, false, 0, two.as_ptr().cast::<u8>()) });
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn qpc_stamps_convert_with_query_performance_frequency() {
        assert_eq!(qpc_ticks_to_seconds(10_000_000, 10_000_000), 1.0);
        assert_eq!(qpc_ticks_to_seconds(24_000_000, 24_000_000), 1.0);
        assert_eq!(qpc_ticks_to_seconds(12_000_000, 24_000_000), 0.5);
        assert_eq!(qpc_ticks_to_seconds(0, 0), 0.0);
    }

    /// R1-3: the signature is the C literal `'ACP2'`, 0x41435032, not its bytes in memory order.
    #[test]
    fn a_stamp_is_read_where_windows_signs_the_longer_structure() {
        let mut property = APO_CONNECTION_PROPERTY_V2 {
            u64QPCTime: 77,
            ..Default::default()
        };
        property.property.u32Signature = 0x4143_5032;
        let connection = (&raw const property).cast::<APO_CONNECTION_PROPERTY>();
        assert_eq!(unsafe { qpc_stamp(connection) }, Some(77));
        // The shorter structure has nothing after it to read.
        let plain = APO_CONNECTION_PROPERTY::default();
        assert_eq!(unsafe { qpc_stamp(&raw const plain) }, None);
    }
}
