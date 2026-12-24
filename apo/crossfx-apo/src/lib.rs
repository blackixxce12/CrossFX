//! CrossFX's Windows 11 render Audio Processing Object (`crossfx_apo.dll`), design rev 4
//! (R4-D36…D40).
//!
//! Loaded inside `audiodg.exe` (`LOCAL SERVICE`). Hand-written aggregatable COM object around
//! `crossfx_dsp::Engine`:
//!
//! 1. **Aggregation:** `audiodg.exe` creates APOs with a non-null `pUnkOuter`; a non-delegating
//!    inner `IUnknown` and delegating outer `IUnknown`s on every interface are provided by hand
//!    (non-aggregated creation is answered too).
//! 2. **Real-time safety (`APOProcess`):** zero heap allocations, zero locks, zero syscalls, zero
//!    logging; `catch_unwind` is only a backstop that falls back to a bit-exact copy. The lease
//!    is a frame budget consumed here by plain arithmetic, so processing stops even if the
//!    non-RT watcher thread hangs (rev 4 R4-D37).
//! 3. **DEFAULT only:** the object processes in `AUDIO_SIGNALPROCESSINGMODE_DEFAULT` only; any
//!    other mode or an unknown `Initialize` structure is bit-exact pass-through with latency 0
//!    for its life (rev 4 R4-D36).
//! 4. **Hostile bytes:** the CAPX `User` blob is decoded by `crossfx_core::apo::decode_apo_blob`
//!    (16-byte header, major/minor/length, ≤ 4096 bytes, allocation-free, `sanitise`); a
//!    malformed, oversized, wrong-major or stale/future blob is disengaged and drops the old
//!    snapshot.
//! 5. **One non-RT watcher thread per locked DEFAULT object** (rev 4 R4-D38, owner's decision of
//!    2026-12-15, confirmed by E1b P5′/P12′): it watches the endpoint's `User` key with
//!    `RegNotifyChangeKeyValue`, re-reads the store through CAPX on a change or the 1 s tick,
//!    publishes through a wait-free triple buffer, writes the heartbeat and post-DSP meters to
//!    the CAPX `Volatile` store, and exits on unlock/drop with a bounded join. No file I/O, no
//!    raw registry values, no global panic hook. It also designs the output calibration for the
//!    locked format, and reports the calibration window's test sound (blob v1.2).

#![allow(non_snake_case)]
#![allow(clippy::missing_safety_doc)]
#![allow(clippy::too_many_arguments)]

mod capture;
mod capture_shell;
mod dsp_shell;
mod mediatype;
mod probe_seat;
mod resample;
mod watcher;

#[cfg(feature = "test-hooks")]
mod test_hooks;
#[cfg(feature = "test-hooks")]
pub use test_hooks::{
    crossfx_apo_arm_fault, crossfx_apo_arm_oom, crossfx_apo_clear_fake_qpc,
    crossfx_apo_context_key_add, crossfx_apo_context_keys_clear, crossfx_apo_context_keys_reset,
    crossfx_apo_disable_watcher, crossfx_apo_live_objects, crossfx_apo_set_fake_qpc_seconds,
    crossfx_apo_thread_allocs,
};

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::mem::{ManuallyDrop, offset_of, size_of};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crossfx_core::apo::{
    APO_BLOB_KNOWN_MINOR, APO_BLOB_MAX_LEN, APO_CONTEXT_GUID_U128, APO_DISCOVERY_GUID_U128,
    APO_HEARTBEAT_PID, APO_LEASE_MS, APO_METERS_PID, APO_PARAMS_FMTID_U128, APO_PARAMS_PID,
    APO_PROBE_PID, ApoAckState, ApoControlBlob, ApoHeartbeat, ApoMeters, ApoProbeStatus,
    CLSID_RENDER_APO_U128, decode_apo_blob, encode_apo_heartbeat, encode_apo_meters,
    encode_apo_probe,
};
use crossfx_core::calibration::Layout;
use crossfx_dsp::calibrated::StageDesign;
use triple_buffer::TripleBuffer;
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOINTERFACE,
    E_OUTOFMEMORY, E_POINTER, HANDLE, PROPERTYKEY, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::{
    APO_CONNECTION_DESCRIPTOR, APO_CONNECTION_PROPERTY, APO_FLAG_DEFAULT, APO_NOTIFICATION,
    APO_NOTIFICATION_DESCRIPTOR, APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE,
    APO_REG_PROPERTIES, APOERR_ALREADY_INITIALIZED, APOERR_FORMAT_NOT_SUPPORTED,
    APOERR_NUM_CONNECTIONS_INVALID, APOInitSystemEffects, APOInitSystemEffects2,
    APOInitSystemEffects3, AUDIO_SYSTEMEFFECT, AUDIO_SYSTEMEFFECT_STATE,
    AUDIO_SYSTEMEFFECT_STATE_ON, AUDIO_SYSTEMEFFECTS_PROPERTY_CHANGE_APO_NOTIFICATION_DESCRIPTOR,
    BUFFER_SILENT, BUFFER_VALID, IAudioMediaType, IAudioProcessingObject,
    IAudioProcessingObject_Vtbl, IAudioProcessingObjectConfiguration,
    IAudioProcessingObjectConfiguration_Vtbl, IAudioProcessingObjectNotifications,
    IAudioProcessingObjectNotifications_Vtbl, IAudioProcessingObjectRT,
    IAudioProcessingObjectRT_Vtbl, IAudioSystemEffects, IAudioSystemEffects_Vtbl,
    IAudioSystemEffects2, IAudioSystemEffects2_Vtbl, IAudioSystemEffects3,
    IAudioSystemEffects3_Vtbl, UNCOMPRESSEDAUDIOFORMAT,
};
use windows::Win32::Media::Audio::{
    AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER, AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_VOLATILE,
    IAudioSystemEffectsPropertyStore, IAudioSystemEffectsPropertyStore_Vtbl, IMMDevice_Vtbl,
    IMMDeviceCollection_Vtbl,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoTaskMemAlloc, CoTaskMemFree, IClassFactory, IClassFactory_Vtbl,
    STGM_READ, STGM_READWRITE,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegOpenKeyExW,
};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Variant::{VARENUM, VT_BLOB, VT_CLSID};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore_Vtbl;
use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR};

use crate::dsp_shell::{DspShell, FormatState, MetersSnapshot, RtControl};
use crate::probe_seat::ProbeSnapshot;

/// COM CLSID of CrossFX's render APO (`{91BC3E81-…}`).
pub const CLSID_CROSSFX_RENDER_APO: GUID = GUID::from_u128(CLSID_RENDER_APO_U128);
/// COM CLSID of CrossFX's capture APO "CrossFX microphone" (`{7C4E2A91-…}`).
pub const CLSID_CROSSFX_CAPTURE_APO: GUID =
    GUID::from_u128(crossfx_core::apo::CLSID_CAPTURE_APO_U128);
static CONTEXT_GUID: GUID = GUID::from_u128(APO_CONTEXT_GUID_U128);
const DISCOVERY_GUID: GUID = GUID::from_u128(APO_DISCOVERY_GUID_U128);
const PARAMS_FMTID: GUID = GUID::from_u128(APO_PARAMS_FMTID_U128);
/// `AUDIO_SIGNALPROCESSINGMODE_DEFAULT`.
const MODE_DEFAULT: GUID = GUID::from_u128(0xC18E_2F7E_933D_4965_B7D1_1EEF_228D_2AF3);
/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`.
pub(crate) const SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

static PARAMS_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_PARAMS_PID,
};
static HEARTBEAT_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_HEARTBEAT_PID,
};
static METERS_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_METERS_PID,
};
static PROBE_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: PARAMS_FMTID,
    pid: APO_PROBE_PID,
};

const ID_CAP: usize = 512;

/// Live COM objects (APO instances + format suggestions + the metatype) for `DllCanUnloadNow`.
pub(crate) static LIVE: AtomicU32 = AtomicU32::new(0);
/// Class-factory `LockServer` count for `DllCanUnloadNow`.
static SERVER_LOCKS: AtomicU32 = AtomicU32::new(0);
/// Watcher threads alive; `DllCanUnloadNow` refuses while any runs.
pub(crate) static THREADS_ALIVE: AtomicU32 = AtomicU32::new(0);
/// Monotonic `LockForProcess` serial for the heartbeat.
static LOCK_SERIAL: AtomicU32 = AtomicU32::new(0);

#[inline]
pub(crate) fn now_filetime() -> u64 {
    // SAFETY: kernel32 call with no pointer arguments; never called on the RT thread.
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}
// ================================================================================================
// Shared state (COM object + watcher thread)
// ================================================================================================

/// Everything the non-RT methods and the watcher thread share. `Arc<Shared>` lets a watcher that
/// is still inside a stuck system call outlive a dropped COM object safely; it only ever touches
/// this structure, never the `RenderApo` vtable object.
struct Shared {
    /// Serialises every non-RT lifecycle and property-store operation. Never taken on RT.
    non_rt: Mutex<NonRt>,
    /// The watcher handle; taken and dropped outside `non_rt` so the join cannot deadlock.
    watcher: Mutex<Option<watcher::Watcher>>,
    /// Bumped on every watcher start and stop: a detached old thread checks it under `non_rt`
    /// before touching the shared state, so it can never publish into a newer lock.
    watcher_epoch: AtomicU64,
    /// The object was initialised as a non-discovery DEFAULT instance.
    is_default: AtomicBool,
    /// A real endpoint device was captured (so the CAPX stores can be opened).
    has_device: AtomicBool,
    /// DEFAULT + non-discovery + device: the only state in which audio is processed.
    active: AtomicBool,
    locked: AtomicBool,
    channels: AtomicU32,
    sample_rate: AtomicU32,
    /// The format's `dwChannelMask`, for the heartbeat.
    channel_mask: AtomicU32,
    lock_serial: AtomicU32,
    /// Last published blob generation, engaged flag and the RT lease budget left.
    last_generation: AtomicU32,
    last_engaged: AtomicBool,
    lease_budget: AtomicU64,
    latency_100ns: AtomicI64,
    /// Cumulative frames seen by `APOProcess` (including pass-through).
    frames_total: AtomicU64,
    /// Frames processed by the DSP path (the engine's processed-audio accumulator, zeroed by
    /// event slot 2 `ResetProcessedTime`).
    processed_frames: AtomicU64,
    /// The test sound that may start now ([`crossfx_core::apo::ApoProbeArm::id`]), 0 for none:
    /// written by the control thread, which has the clock to tell a request from one left over.
    probe_open: AtomicU64,
    /// Non-RT -> RT: the published control blob and its designed calibration (wait-free).
    tb_in: UnsafeCell<triple_buffer::Input<RtControl>>,
    tb_out: UnsafeCell<triple_buffer::Output<RtControl>>,
    /// RT -> non-RT: the post-DSP meters snapshot and the test sound's state (wait-free).
    tb_meters_in: UnsafeCell<triple_buffer::Input<MetersSnapshot>>,
    tb_meters_out: UnsafeCell<triple_buffer::Output<MetersSnapshot>>,
    /// RT-only lease bookkeeping (never touched by the non-RT side while locked).
    rt: UnsafeCell<RtState>,
    /// The persistent DSP shell; non-RT creates/resets/locks under `non_rt`, RT processes
    /// without a lock (the COM contract forbids concurrent Lock/Unlock/Reset/Process).
    dsp: UnsafeCell<Option<DspShell>>,
}

#[derive(Default)]
struct RtState {
    has_blob: bool,
    last_generation: u32,
    last_renewed_at: u64,
    last_engaged: bool,
    last_wanted: bool,
    budget_left: u64,
}

// SAFETY: `Shared` is shared by the COM object's threads and one watcher thread. The non-RT
// fields are guarded by `non_rt`; the triple buffers have one writer and one reader by contract;
// `rt` and `dsp` are RT-owned while locked (COM calls Lock/Unlock/Reset/Process serially) and
// non-RT only outside processing.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

struct NonRt {
    /// Owned `IMMDevice` reference captured at `Initialize`, released in `Drop`.
    device: *mut c_void,
    endpoint_id: [u16; ID_CAP],
    id_len: usize,
    initialized: bool,
    discovery_only: bool,
    /// The lock accepted an out-of-scope format or an allocation failure.
    unsupported_format: bool,
    out_of_memory: bool,
    /// The last decoded raw blob (its lease is re-evaluated at every tick).
    raw_blob: Option<ApoControlBlob>,
    /// The last blob published to the RT side (dedup).
    last_published: Option<ApoControlBlob>,
    /// Processing mode code reported in the heartbeat (`0` = DEFAULT; nonzero = explicit mode).
    mode_code: u32,
    /// Major/minor version of the last blob the effect decoded (`0` before any).
    applied_major: u16,
    applied_minor: u16,
    /// The locked format, as the calibration is designed for it.
    rate: f64,
    layout: Layout,
    /// The calibration last published, designed.
    design: StageDesign,
    /// When the lock was taken (UTC `FILETIME`): a test sound asked for before it is not for it.
    locked_at: u64,
    /// The test sound's state last written to the `Volatile` store.
    probe_written: ProbeSnapshot,
}

impl Default for NonRt {
    fn default() -> Self {
        Self {
            device: null_mut(),
            endpoint_id: [0; ID_CAP],
            id_len: 0,
            initialized: false,
            discovery_only: false,
            unsupported_format: false,
            out_of_memory: false,
            raw_blob: None,
            last_published: None,
            mode_code: 0,
            applied_major: 0,
            applied_minor: 0,
            rate: 48_000.0,
            layout: Layout::default(),
            design: StageDesign::default(),
            locked_at: 0,
            probe_written: ProbeSnapshot::default(),
        }
    }
}

impl Drop for NonRt {
    fn drop(&mut self) {
        if !self.device.is_null() {
            // SAFETY: the reference was acquired at `Initialize` and is released once.
            unsafe {
                com_release(self.device);
            }
            self.device = null_mut();
        }
    }
}

impl Shared {
    fn new() -> Arc<Self> {
        let (tb_in, tb_out) = TripleBuffer::new(&RtControl::default()).split();
        let (tb_meters_in, tb_meters_out) = TripleBuffer::new(&MetersSnapshot::default()).split();
        Arc::new(Self {
            non_rt: Mutex::new(NonRt::default()),
            watcher: Mutex::new(None),
            watcher_epoch: AtomicU64::new(0),
            is_default: AtomicBool::new(false),
            has_device: AtomicBool::new(false),
            active: AtomicBool::new(false),
            locked: AtomicBool::new(false),
            channels: AtomicU32::new(2),
            sample_rate: AtomicU32::new(48_000),
            channel_mask: AtomicU32::new(0),
            probe_open: AtomicU64::new(0),
            lock_serial: AtomicU32::new(0),
            last_generation: AtomicU32::new(0),
            last_engaged: AtomicBool::new(false),
            lease_budget: AtomicU64::new(0),
            latency_100ns: AtomicI64::new(0),
            frames_total: AtomicU64::new(0),
            processed_frames: AtomicU64::new(0),
            tb_in: UnsafeCell::new(tb_in),
            tb_out: UnsafeCell::new(tb_out),
            tb_meters_in: UnsafeCell::new(tb_meters_in),
            tb_meters_out: UnsafeCell::new(tb_meters_out),
            rt: UnsafeCell::new(RtState::default()),
            dsp: UnsafeCell::new(None),
        })
    }

    fn id<'a>(&self, nonrt: &'a NonRt) -> &'a [u16] {
        &nonrt.endpoint_id[..nonrt.id_len.min(ID_CAP)]
    }
}

// ================================================================================================
// Aggregatable Render APO Object
// ================================================================================================

#[repr(C)]
struct RenderApo {
    vtbl_apo: *const IAudioProcessingObject_Vtbl,
    vtbl_rt: *const IAudioProcessingObjectRT_Vtbl,
    vtbl_cfg: *const IAudioProcessingObjectConfiguration_Vtbl,
    vtbl_fx3: *const IAudioSystemEffects3_Vtbl,
    vtbl_notif: *const IAudioProcessingObjectNotifications_Vtbl,
    vtbl_inner: *const IUnknown_Vtbl,

    ref_count: AtomicU32,
    outer: *mut c_void,
    core: Arc<Shared>,
}

impl RenderApo {
    #[inline]
    unsafe fn base(this: *mut c_void, field_offset: usize) -> *mut Self {
        // SAFETY: `this` is a pointer to one of this object's interface vtable fields.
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
            vtbl_inner: &VT_INNER,
            ref_count: AtomicU32::new(1),
            outer,
            core: Shared::new(),
        })))
    }
}

impl Drop for RenderApo {
    fn drop(&mut self) {
        // Stop and join the watcher before the object goes away (the thread holds its own
        // `Arc<Shared>`, so a detached stuck thread stays safe).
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

// ---- raw COM helpers (non-RT) ------------------------------------------------------------------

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

#[inline]
pub(crate) fn guard_hr(f: impl FnOnce() -> HRESULT) -> HRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

// ---- NON-delegating inner IUnknown -------------------------------------------------------------

unsafe extern "system" fn inner_qi(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    guard_hr(|| unsafe {
        if ppv.is_null() || iid.is_null() {
            return E_POINTER;
        }
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_inner));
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
    let apo = unsafe { RenderApo::base(this, offset_of!(RenderApo, vtbl_inner)) };
    unsafe { (*apo).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    let apo = unsafe { RenderApo::base(this, offset_of!(RenderApo, vtbl_inner)) };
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

// ---- Delegating IUnknown (dereferences `outer` once) ------------------------------------------

#[inline]
unsafe fn outer_vtbl(outer: *mut c_void) -> *const IUnknown_Vtbl {
    unsafe { *(outer as *const *const IUnknown_Vtbl) }
}

unsafe extern "system" fn deleg_qi<const OFF: usize>(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    let outer = unsafe { (*RenderApo::base(this, OFF)).outer };
    unsafe { ((*outer_vtbl(outer)).QueryInterface)(outer, iid, ppv) }
}

unsafe extern "system" fn deleg_add_ref<const OFF: usize>(this: *mut c_void) -> u32 {
    let outer = unsafe { (*RenderApo::base(this, OFF)).outer };
    unsafe { ((*outer_vtbl(outer)).AddRef)(outer) }
}

unsafe extern "system" fn deleg_release<const OFF: usize>(this: *mut c_void) -> u32 {
    let outer = unsafe { (*RenderApo::base(this, OFF)).outer };
    unsafe { ((*outer_vtbl(outer)).Release)(outer) }
}

const fn deleg_unknown<const OFF: usize>() -> IUnknown_Vtbl {
    IUnknown_Vtbl {
        QueryInterface: deleg_qi::<OFF>,
        AddRef: deleg_add_ref::<OFF>,
        Release: deleg_release::<OFF>,
    }
}

// ---- CAPX property store access (non-RT) -------------------------------------------------------

pub(crate) unsafe fn open_fx_store(
    device: *mut c_void,
    volatile: bool,
    stgm: u32,
    out: &mut *mut c_void,
) -> HRESULT {
    *out = null_mut();
    if device.is_null() {
        return E_POINTER;
    }
    let mut pv = ManuallyDrop::new(PROPVARIANT::default());
    unsafe {
        (*pv.Anonymous.Anonymous).vt = VT_CLSID;
        (*pv.Anonymous.Anonymous).Anonymous.puuid = &raw const CONTEXT_GUID as *mut GUID;
    }
    let mut fx: *mut c_void = null_mut();
    let hr = unsafe {
        ((*vt::<IMMDevice_Vtbl>(device)).Activate)(
            device,
            &IAudioSystemEffectsPropertyStore::IID,
            CLSCTX_INPROC_SERVER,
            &raw const *pv,
            &raw mut fx,
        )
    };
    if hr.is_err() || fx.is_null() {
        return if hr.is_err() { hr } else { E_POINTER };
    }
    let fv = unsafe { vt::<IAudioSystemEffectsPropertyStore_Vtbl>(fx) };
    let mut store: *mut c_void = null_mut();
    let hr = if volatile {
        unsafe { ((*fv).OpenVolatilePropertyStore)(fx, stgm, &raw mut store) }
    } else {
        unsafe { ((*fv).OpenUserPropertyStore)(fx, stgm, &raw mut store) }
    };
    unsafe { com_release(fx) };
    if hr.is_err() || store.is_null() {
        return if hr.is_err() { hr } else { E_POINTER };
    }
    *out = store;
    S_OK
}

/// Read and decode the control blob from a `User` property store (`&mut` to the IPropertyStore).
/// Every malformed case (wrong `vt`, size > [`APO_BLOB_MAX_LEN`], decode failure) gives `None`,
/// which the caller treats as disengaged.
unsafe fn read_control_blob(store: *mut c_void) -> Option<ApoControlBlob> {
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
        if blob.pBlobData.is_null() || blob.cbSize == 0 || (blob.cbSize as usize) > APO_BLOB_MAX_LEN
        {
            None
        } else {
            let slice =
                unsafe { core::slice::from_raw_parts(blob.pBlobData, blob.cbSize as usize) };
            decode_apo_blob(slice)
        }
    } else {
        None
    };
    let _ = unsafe { PropVariantClear(&raw mut *pv) };
    parsed
}

/// Write a `VT_BLOB` property to the `User` or `Volatile` store and commit it. Non-RT only.
pub(crate) unsafe fn write_blob_property(
    device: *mut c_void,
    volatile: bool,
    key: &PROPERTYKEY,
    bytes: &mut [u8],
) -> bool {
    if device.is_null() || bytes.is_empty() || bytes.len() > u32::MAX as usize {
        return false;
    }
    let mut store: *mut c_void = null_mut();
    let hr = unsafe { open_fx_store(device, volatile, STGM_READWRITE.0, &mut store) };
    if hr.is_err() || store.is_null() {
        return false;
    }
    let mut pv = ManuallyDrop::new(PROPVARIANT::default());
    unsafe {
        (*pv.Anonymous.Anonymous).vt = VT_BLOB;
        (*pv.Anonymous.Anonymous).Anonymous.blob.cbSize = bytes.len() as u32;
        (*pv.Anonymous.Anonymous).Anonymous.blob.pBlobData = bytes.as_mut_ptr();
    }
    let sv = unsafe { vt::<IPropertyStore_Vtbl>(store) };
    let mut ok = false;
    unsafe {
        if ((*sv).SetValue)(store, key, &raw const *pv).is_ok() {
            ok = ((*sv).Commit)(store).is_ok();
        }
        com_release(store);
    }
    ok
}

// ---- Blob publication, heartbeat, meters (non-RT) ---------------------------------------------

/// Publish `blob` to the RT side when it differs from the last published blob, with its calibration
/// designed for the locked format here, off the audio thread. Called with `non_rt` held. Returns
/// `true` when something was written.
fn publish_blob(shared: &Shared, nonrt: &mut NonRt, blob: ApoControlBlob) -> bool {
    if nonrt.last_published == Some(blob) {
        return false;
    }
    nonrt.last_published = Some(blob);
    // A blob that switches the effect off is an empty one: the sound fading out keeps its design.
    if blob.wants_processing()
        && let Some(design) =
            (nonrt.design).next(blob.stages.calibration, Some(nonrt.rate), nonrt.layout)
    {
        nonrt.design = design;
    }
    shared
        .last_generation
        .store(blob.generation, Ordering::Relaxed);
    shared.last_engaged.store(blob.engaged, Ordering::Relaxed);
    shared
        .lease_budget
        .store(blob.budget_frames, Ordering::Relaxed);
    // SAFETY: `non_rt` is held, the RT side only reads `tb_out`.
    unsafe {
        (*shared.tb_in.get()).write(RtControl {
            blob,
            design: nonrt.design,
        });
    }
    true
}

/// Re-read the endpoint's `User` store through CAPX, fail-closed: any absence, wrong type,
/// oversize or malformed body clears the raw snapshot and publishes a disengaged blob.
fn refresh_from_device(shared: &Shared, nonrt: &mut NonRt) -> bool {
    let rate = shared.sample_rate.load(Ordering::Relaxed);
    let dev = nonrt.device;
    let parsed = if dev.is_null() {
        None
    } else {
        let mut store: *mut c_void = null_mut();
        let hr = unsafe { open_fx_store(dev, false, STGM_READ.0, &mut store) };
        if hr.is_ok() && !store.is_null() {
            let parsed = unsafe { read_control_blob(store) };
            unsafe { com_release(store) };
            parsed
        } else {
            None
        }
    };
    // After the read, which may take a while: a blob renewed meanwhile would lie in the future of a
    // clock read before it, and switch the effect off until the next look.
    let now = now_filetime();
    probe_seat::forget_future_claim(now);
    // A clock set back behind the lock would leave every test sound asked for from now on "asked for
    // before it", until the clock has caught up.
    nonrt.locked_at = nonrt.locked_at.min(now);
    match parsed {
        Some(raw) => {
            let effective = raw.published_at(now, rate);
            nonrt.applied_major = crossfx_core::apo::APO_BLOB_MAJOR;
            // The heartbeat reports the highest minor this APO actually applies
            // (`APO_BLOB_KNOWN_MINOR`), never the writer's header minor: a v1.0 reader must not
            // claim v1.1/v1.2, and fields a later minor adds are ignored by this build (future
            // reverb/field compatibility checks gate on `APO_BLOB_KNOWN_MINOR` / this minor).
            nonrt.applied_minor = raw.minor.min(APO_BLOB_KNOWN_MINOR);
            nonrt.raw_blob = Some(raw);
            let open = (effective.stages.probe)
                .filter(|arm| effective.engaged && arm.may_start(now, nonrt.locked_at))
                .map_or(0, |arm| arm.id);
            // Before the blob, so that the audio thread finds the arm open with it.
            shared.probe_open.store(open, Ordering::Release);
            publish_blob(shared, nonrt, effective)
        }
        None => {
            nonrt.raw_blob = None;
            // Missing or malformed blob: no version was applied.
            nonrt.applied_major = 0;
            nonrt.applied_minor = 0;
            shared.probe_open.store(0, Ordering::Release);
            publish_blob(shared, nonrt, ApoControlBlob::default())
        }
    }
}

/// The state reported in the heartbeat from the published blob and the RT budget left.
fn ack_state(shared: &Shared, nonrt: &NonRt) -> ApoAckState {
    if nonrt.out_of_memory {
        return ApoAckState::OutOfMemory;
    }
    if nonrt.unsupported_format {
        return ApoAckState::UnsupportedFormat;
    }
    if shared.locked.load(Ordering::Acquire)
        && shared.active.load(Ordering::Acquire)
        && nonrt
            .last_published
            .as_ref()
            .is_some_and(ApoControlBlob::wants_processing)
        && shared.lease_budget.load(Ordering::Relaxed) > 0
    {
        ApoAckState::Processing
    } else if nonrt.raw_blob.is_some() {
        ApoAckState::Disengaged
    } else {
        ApoAckState::PassThrough
    }
}

fn build_heartbeat(shared: &Shared, nonrt: &NonRt) -> ApoHeartbeat {
    ApoHeartbeat {
        pid: std::process::id(),
        lock_serial: shared.lock_serial.load(Ordering::Relaxed),
        mode: nonrt.mode_code,
        applied_generation: shared.last_generation.load(Ordering::Relaxed),
        applied_major: nonrt.applied_major,
        applied_minor: nonrt.applied_minor,
        state: ack_state(shared, nonrt),
        sample_rate: shared.sample_rate.load(Ordering::Relaxed),
        channels: shared.channels.load(Ordering::Relaxed),
        frames_total: shared.frames_total.load(Ordering::Relaxed),
        processed_frames: shared.processed_frames.load(Ordering::Relaxed),
        written_at: now_filetime(),
        budget_left_frames: shared.lease_budget.load(Ordering::Relaxed),
        known_minor: APO_BLOB_KNOWN_MINOR,
        channel_mask: shared.channel_mask.load(Ordering::Relaxed),
    }
}

/// Write the heartbeat to the `Volatile` store (DEFAULT, locked objects only).
fn write_heartbeat(shared: &Shared, nonrt: &NonRt) -> bool {
    if nonrt.device.is_null() {
        return false;
    }
    let mut bytes = encode_apo_heartbeat(&build_heartbeat(shared, nonrt));
    unsafe { write_blob_property(nonrt.device, true, &HEARTBEAT_KEY, &mut bytes) }
}

/// Zero the exported meters when the effect stops processing (unlock or disengage).
fn write_inactive_meters(shared: &Shared, nonrt: &NonRt) {
    if nonrt.device.is_null() {
        return;
    }
    let meters = ApoMeters {
        sample_rate: shared.sample_rate.load(Ordering::Relaxed),
        written_at: now_filetime(),
        ..ApoMeters::default()
    };
    let mut bytes = encode_apo_meters(&meters);
    unsafe { write_blob_property(nonrt.device, true, &METERS_KEY, &mut bytes) };
}

/// Report the test sound's state to the `Volatile` store when it changed. Only the object that took
/// it up has one to report. Called with `non_rt` held.
fn report_probe(shared: &Shared, nonrt: &mut NonRt, state: ProbeSnapshot) {
    if state.id == 0 || state == nonrt.probe_written || nonrt.device.is_null() {
        return;
    }
    let mut bytes = encode_apo_probe(&ApoProbeStatus {
        pid: std::process::id(),
        lock_serial: shared.lock_serial.load(Ordering::Relaxed),
        id: state.id,
        generation: state.generation,
        phase: state.phase,
        slider_limits: state.slider_limits,
        written_at: now_filetime(),
    });
    // A write that failed is tried again at the next wake.
    if unsafe { write_blob_property(nonrt.device, true, &PROBE_KEY, &mut bytes) } {
        nonrt.probe_written = state;
    }
}

// ---- Watcher callback (non-RT thread) ---------------------------------------------------------

#[derive(Default)]
struct WatchLocal {
    last_heartbeat: Option<ApoHeartbeat>,
    last_meters: Option<ApoMeters>,
    last_frames_seen: u64,
    last_processing: bool,
}

/// The watcher thread's work. It takes `non_rt` for the store read and the heartbeat, never
/// blocks the RT side (publication is a wait-free triple-buffer write), and returns the next
/// cadence.
fn on_watcher_wake(
    shared: &Shared,
    local: &mut WatchLocal,
    wake: watcher::Wake,
    epoch: u64,
) -> watcher::WakeMode {
    let mut mode = watcher::WakeMode::Idle;
    let Ok(mut nonrt) = shared.non_rt.lock() else {
        return mode;
    };
    if shared.watcher_epoch.load(Ordering::Acquire) != epoch {
        return mode;
    }
    if !shared.locked.load(Ordering::Acquire) || nonrt.discovery_only || nonrt.device.is_null() {
        return mode;
    }

    if wake.refresh {
        refresh_from_device(shared, &mut nonrt);
    }
    let processing = ack_state(shared, &nonrt) == ApoAckState::Processing;
    // SAFETY: `non_rt` is held: one reader of `tb_meters_out`; RT is the only writer of
    // `tb_meters_in`.
    let snapshot = unsafe { *(*shared.tb_meters_out.get()).read() };
    report_probe(shared, &mut nonrt, snapshot.probe);

    if wake.refresh || wake.heartbeat || local.last_heartbeat.is_none() {
        let hb = build_heartbeat(shared, &nonrt);
        if wake.heartbeat || local.last_heartbeat != Some(hb) {
            let mut bytes = encode_apo_heartbeat(&hb);
            unsafe { write_blob_property(nonrt.device, true, &HEARTBEAT_KEY, &mut bytes) };
            local.last_heartbeat = Some(hb);
        }
    }

    if processing {
        if wake.meters {
            let written_at = now_filetime();
            let meters = snapshot.to_apo(written_at);
            if local.last_meters != Some(meters) {
                let mut bytes = encode_apo_meters(&meters);
                unsafe { write_blob_property(nonrt.device, true, &METERS_KEY, &mut bytes) };
                local.last_meters = Some(meters);
            }
        }
    } else if local.last_processing {
        // Processing stopped (disengage/stale/lease): zero the meters once so the UI falls silent.
        write_inactive_meters(shared, &nonrt);
        local.last_meters = Some(ApoMeters {
            sample_rate: shared.sample_rate.load(Ordering::Relaxed),
            ..ApoMeters::default()
        });
    }

    let total = shared.frames_total.load(Ordering::Relaxed);
    let flowing = total != local.last_frames_seen;
    local.last_frames_seen = total;
    local.last_processing = processing;
    if processing {
        mode = if flowing || local.last_meters.is_some_and(|m| m.active) {
            watcher::WakeMode::FastMeters
        } else {
            watcher::WakeMode::WatchFrames
        };
    }
    // The window follows a test sound as it plays, and a measurement times itself by it.
    let open = shared.probe_open.load(Ordering::Acquire);
    if snapshot.probe.is_live() || (open != 0 && open != snapshot.probe.id) {
        mode = watcher::WakeMode::FastMeters;
    }
    mode
}

/// Start the watcher for a freshly locked DEFAULT object (called with `non_rt` held, after the
/// initial refresh and heartbeat; the callback waits for `non_rt` until the lock is released).
/// `None` when the endpoint id is malformed or the thread cannot start; the frame budget remains
/// the stop mechanism.
fn start_watcher(shared: &Arc<Shared>, endpoint_id: &str) -> Option<watcher::Watcher> {
    #[cfg(feature = "test-hooks")]
    if test_hooks::watcher_disabled() {
        return None;
    }
    let key = watcher::user_key_path(endpoint_id, crossfx_core::apo::APO_CONTEXT_GUID)?;
    let epoch = shared.watcher_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    let cb_shared = Arc::clone(shared);
    let mut local = WatchLocal::default();
    // The closure captures its own Arc<Shared>; a detached stuck thread keeps the shared state
    // alive without touching the COM object.
    watcher::Watcher::spawn(Some(key), move |wake| {
        on_watcher_wake(&cb_shared, &mut local, wake, epoch)
    })
}

// ---- Format negotiation helpers ----------------------------------------------------------------

pub(crate) unsafe fn uncompressed(raw: *mut c_void) -> Option<UNCOMPRESSEDAUDIOFORMAT> {
    if raw.is_null() {
        return None;
    }
    let mt = ManuallyDrop::new(unsafe { IAudioMediaType::from_raw(raw) });
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    if unsafe { mt.GetUncompressedAudioFormat(&raw mut f) }.is_ok() {
        Some(f)
    } else {
        None
    }
}

#[inline]
pub(crate) fn is_float32(f: &UNCOMPRESSEDAUDIOFORMAT) -> bool {
    f.guidFormatType == SUBTYPE_IEEE_FLOAT
        && f.dwBytesPerSampleContainer == 4
        && f.dwValidBitsPerSample == 32
        && f.dwSamplesPerFrame > 0
        && f.fFramesPerSecond.is_finite()
        && f.fFramesPerSecond > 0.0
}

unsafe fn format_supported(
    opposite: *mut c_void,
    req: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { *out = null_mut() };
    let Some(f) = (unsafe { uncompressed(req) }) else {
        return APOERR_FORMAT_NOT_SUPPORTED;
    };
    if f.dwSamplesPerFrame == 0 || !f.fFramesPerSecond.is_finite() || f.fFramesPerSecond <= 0.0 {
        return APOERR_FORMAT_NOT_SUPPORTED;
    }
    if let Some(opp) = unsafe { uncompressed(opposite) }
        && (opp.dwSamplesPerFrame != f.dwSamplesPerFrame
            || (opp.fFramesPerSecond - f.fFramesPerSecond).abs() > 0.5)
    {
        return unsafe { s_false_suggest(&opp, out) };
    }
    if is_float32(&f) {
        let mt = ManuallyDrop::new(unsafe { IAudioMediaType::from_raw(req) });
        let owned = (*mt).clone();
        unsafe { *out = owned.into_raw() };
        S_OK
    } else {
        unsafe { s_false_suggest(&f, out) }
    }
}

#[allow(non_snake_case)]
unsafe fn s_false_suggest(f: &UNCOMPRESSEDAUDIOFORMAT, out: *mut *mut c_void) -> HRESULT {
    let ch = f.dwSamplesPerFrame.max(1);
    let rate = if f.fFramesPerSecond.is_finite() && f.fFramesPerSecond > 0.0 {
        f.fFramesPerSecond
    } else {
        48_000.0
    };
    unsafe { *out = mediatype::new_float(ch, rate) };
    S_FALSE
}

// ---- IAudioProcessingObject --------------------------------------------------------------------

unsafe extern "system" fn apo_reset(this: *mut c_void) -> HRESULT {
    guard_hr(|| unsafe {
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_apo));
        let shared = &*apo;
        let Ok(_guard) = shared.core.non_rt.lock() else {
            return E_FAIL;
        };
        if !shared.core.locked.load(Ordering::Acquire) {
            // SAFETY: non_rt is held and the object is not locked.
            if let Some(dsp) = (*shared.core.dsp.get()).as_mut() {
                dsp.reset();
            }
        }
        S_OK
    })
}

unsafe extern "system" fn apo_get_latency(this: *mut c_void, p: *mut i64) -> HRESULT {
    guard_hr(|| unsafe {
        if p.is_null() {
            return E_POINTER;
        }
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_apo));
        let shared = &*apo;
        if !shared.core.active.load(Ordering::Acquire)
            || !shared.core.locked.load(Ordering::Acquire)
        {
            *p = 0;
        } else {
            *p = shared.core.latency_100ns.load(Ordering::Relaxed);
        }
        S_OK
    })
}

unsafe extern "system" fn apo_get_reg_props(
    _t: *mut c_void,
    pp: *mut *mut APO_REG_PROPERTIES,
) -> HRESULT {
    guard_hr(|| unsafe {
        if pp.is_null() {
            return E_POINTER;
        }
        *pp = null_mut();
        let p = CoTaskMemAlloc(size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        let mut props = APO_REG_PROPERTIES {
            clsid: CLSID_CROSSFX_RENDER_APO,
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
        copy_wide(&mut props.szFriendlyName, "CrossFX Audio Processing Object");
        copy_wide(&mut props.szCopyrightInfo, "AGPL-3.0-or-later");
        p.write(props);
        *pp = p;
        S_OK
    })
}

struct InitData {
    known: bool,
    discovery: bool,
    mode: GUID,
    collection: *mut c_void,
}

unsafe fn classify_init(cb: usize, p: *const u8) -> InitData {
    let unknown = InitData {
        known: false,
        discovery: false,
        mode: GUID::zeroed(),
        collection: null_mut(),
    };
    if cb == 0 || p.is_null() {
        return unknown;
    }
    let raw_coll = |c: &ManuallyDrop<Option<windows::Win32::Media::Audio::IMMDeviceCollection>>| {
        c.as_ref().map_or(null_mut(), Interface::as_raw)
    };
    if cb == size_of::<APOInitSystemEffects3>() {
        let s = unsafe { &*(p as *const APOInitSystemEffects3) };
        InitData {
            known: true,
            discovery: s.InitializeForDiscoveryOnly.as_bool(),
            mode: s.AudioProcessingMode,
            collection: raw_coll(&s.pDeviceCollection),
        }
    } else if cb == size_of::<APOInitSystemEffects2>() {
        let s = unsafe { &*(p as *const APOInitSystemEffects2) };
        InitData {
            known: true,
            discovery: s.InitializeForDiscoveryOnly.as_bool(),
            mode: s.AudioProcessingMode,
            collection: raw_coll(&s.pDeviceCollection),
        }
    } else if cb == size_of::<APOInitSystemEffects>() {
        let s = unsafe { &*(p as *const APOInitSystemEffects) };
        InitData {
            known: true,
            discovery: false,
            mode: MODE_DEFAULT,
            collection: raw_coll(&s.pDeviceCollection),
        }
    } else {
        unknown
    }
}

pub(crate) fn user_context_key_exists(endpoint_id: &str) -> bool {
    #[cfg(feature = "test-hooks")]
    if let Some(found) = test_hooks::context_key_override(endpoint_id) {
        return found;
    }
    let Some(path) = watcher::user_key_path(endpoint_id, crossfx_core::apo::APO_CONTEXT_GUID)
    else {
        return false;
    };
    let path_w: Vec<u16> = path.encode_utf16().chain(core::iter::once(0)).collect();
    let mut hkey = HKEY::default();
    let ok = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path_w.as_ptr()),
            Some(0),
            KEY_READ | KEY_WOW64_64KEY,
            &raw mut hkey,
        )
    } == windows::Win32::Foundation::ERROR_SUCCESS;
    if ok {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }
    ok
}

/// The collection item to treat as this object's endpoint: the single item whose CrossFX context
/// key is present, else the last item (what E1b saw audiodg pass). Pure so it is unit-tested.
pub(crate) fn choose_collection_index(keyed: &[u32], count: u32) -> u32 {
    if keyed.len() == 1 {
        keyed[0]
    } else {
        count.saturating_sub(1)
    }
}

unsafe fn capture_device(nonrt: &mut NonRt, coll: *mut c_void) {
    if coll.is_null() {
        return;
    }
    let cv = unsafe { vt::<IMMDeviceCollection_Vtbl>(coll) };
    let mut n: u32 = 0;
    let hr = unsafe { ((*cv).GetCount)(coll, &raw mut n) };
    if hr.is_err() || n == 0 {
        return;
    }
    // Choose the collection item whose endpoint carries CrossFX's context key; where that is not
    // exactly one (or the key cannot be read yet), fall back to the last item, which E1b's live
    // run showed to be the endpoint being initialised.
    let mut keyed: Vec<u32> = Vec::new();
    for index in 0..n {
        let mut probe: *mut c_void = null_mut();
        if unsafe { ((*cv).Item)(coll, index, &raw mut probe) }.is_err() || probe.is_null() {
            continue;
        }
        let mut id = PWSTR::null();
        let hr = unsafe { ((*vt::<IMMDevice_Vtbl>(probe)).GetId)(probe, &raw mut id) };
        if hr.is_ok() && !id.is_null() {
            let text = String::from_utf16_lossy(unsafe { id.as_wide() });
            unsafe { CoTaskMemFree(Some(id.0.cast_const().cast())) };
            if user_context_key_exists(&text) {
                keyed.push(index);
            }
        }
        unsafe { com_release(probe) };
    }
    let chosen = choose_collection_index(&keyed, n);
    let mut dev: *mut c_void = null_mut();
    let hr = unsafe { ((*cv).Item)(coll, chosen, &raw mut dev) };
    if hr.is_err() || dev.is_null() {
        return;
    }
    let old = nonrt.device;
    nonrt.device = dev;
    if !old.is_null() {
        unsafe { com_release(old) };
    }
    nonrt.id_len = 0;
    let mut id = PWSTR::null();
    let hr = unsafe { ((*vt::<IMMDevice_Vtbl>(dev)).GetId)(dev, &raw mut id) };
    if hr.is_ok() && !id.is_null() {
        let slice = unsafe { id.as_wide() };
        let len = slice.len();
        if len > 0 && len <= ID_CAP {
            unsafe {
                core::ptr::copy_nonoverlapping(id.0, nonrt.endpoint_id.as_mut_ptr(), len);
                nonrt.id_len = len;
            }
        }
        unsafe { CoTaskMemFree(Some(id.0.cast_const().cast())) };
    }
    // An endpoint id that is not a valid MMDevice id cannot name the CAPX store or the context
    // key: leave `device` null so the object stays pass-through with no watcher/heartbeat.
    let valid_id = nonrt.id_len > 0 && {
        let text = String::from_utf16_lossy(unsafe {
            core::slice::from_raw_parts(nonrt.endpoint_id.as_ptr(), nonrt.id_len)
        });
        watcher::user_key_path(&text, crossfx_core::apo::APO_CONTEXT_GUID).is_some()
    };
    if !valid_id {
        let dev = nonrt.device;
        nonrt.device = null_mut();
        nonrt.id_len = 0;
        if !dev.is_null() {
            unsafe {
                com_release(dev);
            }
        }
    }
}

unsafe extern "system" fn apo_initialize(this: *mut c_void, cb: u32, p: *const u8) -> HRESULT {
    guard_hr(|| unsafe {
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_apo));
        let shared = &*apo;
        let Ok(mut nonrt) = shared.core.non_rt.lock() else {
            return E_FAIL;
        };
        if nonrt.initialized {
            return APOERR_ALREADY_INITIALIZED;
        }
        let d = classify_init(cb as usize, p);
        // The render EFX is not a per-stream-mode instance; a zero mode (or struct 1, which has no
        // mode field) means DEFAULT. Explicit other modes stay pass-through for the object's life.
        let is_default =
            d.known && !d.discovery && (d.mode == MODE_DEFAULT || d.mode == GUID::zeroed());
        nonrt.initialized = true;
        nonrt.discovery_only = d.discovery;
        nonrt.mode_code = if d.mode == MODE_DEFAULT || d.mode == GUID::zeroed() {
            0
        } else {
            1
        };
        capture_device(&mut nonrt, d.collection);
        let has_device = !nonrt.device.is_null();
        drop(nonrt);
        shared.core.is_default.store(is_default, Ordering::Release);
        shared.core.has_device.store(has_device, Ordering::Release);
        shared
            .core
            .active
            .store(is_default && has_device, Ordering::Release);
        S_OK
    })
}

unsafe extern "system" fn apo_is_in_fmt(
    _t: *mut c_void,
    opp: *mut c_void,
    req: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    guard_hr(|| unsafe { format_supported(opp, req, out) })
}

unsafe extern "system" fn apo_is_out_fmt(
    _t: *mut c_void,
    opp: *mut c_void,
    req: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    guard_hr(|| unsafe { format_supported(opp, req, out) })
}

unsafe extern "system" fn apo_in_chan(this: *mut c_void, p: *mut u32) -> HRESULT {
    guard_hr(|| unsafe {
        if p.is_null() {
            return E_POINTER;
        }
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_apo));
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
    guard_hr(|| unsafe {
        if n_in != 1 || n_out != 1 {
            return APOERR_NUM_CONNECTIONS_INVALID;
        }
        if pp_in.is_null() || pp_out.is_null() {
            return E_POINTER;
        }
        if (*pp_in).is_null() || (*pp_out).is_null() {
            return E_POINTER;
        }
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_cfg));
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
        let Some(f_in) = uncompressed(raw_in) else {
            return E_INVALIDARG;
        };
        let Some(f_out) = uncompressed(raw_out) else {
            return E_INVALIDARG;
        };
        if !is_float32(&f_in) || !is_float32(&f_out) {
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
        let is_default =
            shared.is_default.load(Ordering::Acquire) && shared.has_device.load(Ordering::Acquire);
        let channels = f_in.dwSamplesPerFrame;
        let rate = f_in.fFramesPerSecond;
        shared.channels.store(channels, Ordering::Relaxed);
        shared
            .sample_rate
            .store(rate.round().max(0.0) as u32, Ordering::Relaxed);
        shared
            .channel_mask
            .store(f_in.dwChannelMask, Ordering::Relaxed);
        nonrt.rate = f64::from(rate);
        nonrt.layout = Layout::of_mask(f_in.dwChannelMask, channels as usize);
        nonrt.locked_at = now_filetime();
        nonrt.probe_written = ProbeSnapshot::default();
        shared.probe_open.store(0, Ordering::Release);
        let serial = LOCK_SERIAL.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        shared.lock_serial.store(serial, Ordering::Relaxed);
        nonrt.unsupported_format = false;
        nonrt.out_of_memory = false;
        nonrt.raw_blob = None;
        nonrt.last_published = None;
        nonrt.applied_major = 0;
        nonrt.applied_minor = 0;
        shared.last_generation.store(0, Ordering::Relaxed);
        shared.last_engaged.store(false, Ordering::Relaxed);
        shared.lease_budget.store(0, Ordering::Relaxed);
        shared.latency_100ns.store(0, Ordering::Relaxed);
        // SAFETY: `non_rt` is held; the RT side is not processing before `locked` is set.
        *shared.rt.get() = RtState::default();
        // The last lock's meters and test sound are not this one's.
        (*shared.tb_meters_in.get()).write(MetersSnapshot::default());

        if is_default {
            // SAFETY: `non_rt` is held and the object is not locked. A failed allocation at an
            // earlier lock is retried here; the lock is accepted as pass-through on failure.
            if (*shared.dsp.get()).is_none() {
                match DspShell::try_new() {
                    Ok(shell) => *shared.dsp.get() = Some(shell),
                    Err(()) => nonrt.out_of_memory = true,
                }
            }
            if let Some(dsp) = (*shared.dsp.get()).as_mut() {
                dsp.lock_format(rate, channels as usize, f_in.dwChannelMask);
                match dsp.format_state() {
                    FormatState::InScope => {
                        shared
                            .latency_100ns
                            .store(dsp.latency_100ns(), Ordering::Relaxed);
                    }
                    FormatState::Unsupported => {
                        nonrt.unsupported_format = true;
                        shared.latency_100ns.store(0, Ordering::Relaxed);
                    }
                }
            } else {
                nonrt.out_of_memory = true;
                shared.latency_100ns.store(0, Ordering::Relaxed);
            }
        }
        shared.locked.store(true, Ordering::Release);
        if is_default {
            refresh_from_device(shared, &mut nonrt);
            write_heartbeat(shared, &nonrt);
            let id = String::from_utf16_lossy(shared.id(&nonrt));
            let watcher = start_watcher(&core_arc, &id);
            // SAFETY: `non_rt` is held; no other thread takes `watcher` before `Unlock`.
            if let Ok(mut slot) = shared.watcher.lock() {
                *slot = watcher;
            }
        }
        drop(nonrt);
        S_OK
    })
}

unsafe extern "system" fn cfg_unlock(this: *mut c_void) -> HRESULT {
    guard_hr(|| unsafe {
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_cfg));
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
            let was_default = shared.is_default.load(Ordering::Acquire);
            shared.locked.store(false, Ordering::Release);
            shared.probe_open.store(0, Ordering::Release);
            shared.last_engaged.store(false, Ordering::Relaxed);
            shared.lease_budget.store(0, Ordering::Relaxed);
            shared.latency_100ns.store(0, Ordering::Relaxed);
            // SAFETY: `non_rt` is held and no RT callback runs once locked is false.
            *shared.rt.get() = RtState::default();
            if was_default && !nonrt.device.is_null() {
                nonrt.raw_blob = None;
                write_heartbeat(shared, &nonrt);
                write_inactive_meters(shared, &nonrt);
                // A sound cut off with its graph has not been heard: said at once, not left to the
                // window's wait.
                if let Some(dsp) = (*shared.dsp.get()).as_mut() {
                    let state = dsp.lose_probe();
                    report_probe(shared, &mut nonrt, state);
                }
            }
            let watcher = slot.take();
            if watcher.is_some() {
                shared.watcher_epoch.fetch_add(1, Ordering::AcqRel);
            }
            watcher
        };
        // Joined outside `non_rt`: the watcher callback takes that lock.
        drop(watcher);
        S_OK
    })
}

// ---- IAudioProcessingObjectRT (REAL TIME — zero alloc, zero lock, zero syscall) ----------------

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
        unsafe { bypass(this, n_in, pp_in, n_out, pp_out) };
    }
}

unsafe extern "system" fn rt_calc_in(_t: *mut c_void, n: u32) -> u32 {
    n
}

unsafe extern "system" fn rt_calc_out(_t: *mut c_void, n: u32) -> u32 {
    n
}

unsafe extern "system" fn bypass(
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
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_rt));
        let shared = &(*apo).core;
        let channels = shared.channels.load(Ordering::Relaxed) as usize;
        let input = &**pp_in;
        let output = &mut **pp_out;
        let frames = input.u32ValidFrameCount;
        output.u32ValidFrameCount = frames;
        if input.u32BufferFlags == BUFFER_SILENT {
            output.u32BufferFlags = BUFFER_SILENT;
            return;
        }
        let src = input.pBuffer as *const f32;
        let dst = output.pBuffer as *mut f32;
        if let Some(samples) = (frames as usize).checked_mul(channels)
            && samples != 0
            && !src.is_null()
            && !dst.is_null()
            && !std::ptr::eq(src, dst)
        {
            core::ptr::copy_nonoverlapping(src, dst, samples);
        }
        output.u32BufferFlags = BUFFER_VALID;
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
    let apo = unsafe { RenderApo::base(this, offset_of!(RenderApo, vtbl_rt)) };
    let shared = unsafe { &(*apo).core };

    #[cfg(feature = "test-hooks")]
    if test_hooks::take_fault_arm() {
        panic!("crossfx-apo: test-hooks induced fault");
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
    let src = input.pBuffer as *const f32;
    let dst = output.pBuffer as *mut f32;
    if dst.is_null() {
        output.u32BufferFlags = input.u32BufferFlags;
        return;
    }
    if input.u32BufferFlags == BUFFER_SILENT || src.is_null() {
        unsafe { core::slice::from_raw_parts_mut(dst, samples).fill(0.0) };
    } else if !std::ptr::eq(src, dst) {
        unsafe { core::ptr::copy_nonoverlapping(src, dst, samples) };
    }

    if !shared.locked.load(Ordering::Acquire) || !shared.active.load(Ordering::Acquire) {
        // Not a locked DEFAULT real endpoint: direct copy (already copied; silent stays silent).
        output.u32BufferFlags = input.u32BufferFlags;
        return;
    }

    // SAFETY: while locked, `dsp` is initialised and only RT touches it; COM forbids concurrent
    // Lock/Unlock/Reset/Process.
    let dsp_slot = unsafe { &mut *shared.dsp.get() };
    let Some(dsp) = dsp_slot.as_mut() else {
        output.u32BufferFlags = input.u32BufferFlags;
        return;
    };

    // The published blob and the RT lease budget (plain arithmetic, no clock/syscall).
    // SAFETY: RT is the only reader of `tb_out`, and nothing else takes a reference to it.
    let control = unsafe { (*shared.tb_out.get()).read() };
    let blob = &control.blob;
    let want_processing = blob.wants_processing();
    let rt = unsafe { &mut *shared.rt.get() };
    if !rt.has_blob
        || blob.generation != rt.last_generation
        || blob.renewed_at != rt.last_renewed_at
        || blob.engaged != rt.last_engaged
        || want_processing != rt.last_wanted
    {
        rt.has_blob = true;
        rt.last_generation = blob.generation;
        rt.last_renewed_at = blob.renewed_at;
        rt.last_engaged = blob.engaged;
        rt.last_wanted = want_processing;
        rt.budget_left = blob.budget_frames;
    }
    let desired = if want_processing && rt.budget_left >= u64::from(frames) {
        rt.budget_left -= u64::from(frames);
        shared.lease_budget.store(rt.budget_left, Ordering::Relaxed);
        true
    } else {
        if want_processing {
            rt.budget_left = 0;
            shared.lease_budget.store(0, Ordering::Relaxed);
        }
        false
    };

    let slice = unsafe { core::slice::from_raw_parts_mut(dst, samples) };
    let open = shared.probe_open.load(Ordering::Acquire);
    let _processed = dsp.process_block(slice, frames as usize, desired, control, open);
    let snapshot = dsp.meters();
    shared
        .processed_frames
        .store(snapshot.frames_processed, Ordering::Relaxed);
    // SAFETY: one RT writer, one watcher reader of the meters triple buffer.
    unsafe {
        (*shared.tb_meters_in.get()).write(snapshot);
    }

    if input.u32BufferFlags == BUFFER_SILENT {
        let nonzero = slice.iter().any(|&s| s != 0.0);
        output.u32BufferFlags = if nonzero { BUFFER_VALID } else { BUFFER_SILENT };
    } else {
        output.u32BufferFlags = BUFFER_VALID;
    }
}

// ---- IAudioSystemEffects2 / 3 ------------------------------------------------------------------

unsafe extern "system" fn fx2_get_effects(
    _this: *mut c_void,
    pp: *mut *mut GUID,
    pc: *mut u32,
    _e: HANDLE,
) -> HRESULT {
    guard_hr(|| unsafe {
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
    guard_hr(|| unsafe {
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
    guard_hr(|| unsafe {
        if pp.is_null() || count.is_null() {
            return E_POINTER;
        }
        *pp = null_mut();
        *count = 0;
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_notif));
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

unsafe fn same_endpoint(shared: &Shared, nonrt: &NonRt, other: *mut c_void) -> bool {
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
    let mut id = PWSTR::null();
    let hr = unsafe { ((*vt::<IMMDevice_Vtbl>(other)).GetId)(other, &raw mut id) };
    if hr.is_err() || id.is_null() {
        return false;
    }
    let eq = unsafe { id.as_wide() == mine };
    unsafe { CoTaskMemFree(Some(id.0.cast_const().cast())) };
    eq
}

unsafe extern "system" fn notif_handle(this: *mut c_void, notif: *const APO_NOTIFICATION) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if notif.is_null()
            || (*notif).r#type != APO_NOTIFICATION_TYPE_SYSTEM_EFFECTS_PROPERTY_CHANGE
        {
            return;
        }
        let apo = RenderApo::base(this, offset_of!(RenderApo, vtbl_notif));
        let shared = &(*apo).core;
        let Ok(mut nonrt) = shared.non_rt.lock() else {
            return;
        };
        if !shared.locked.load(Ordering::Acquire) || nonrt.discovery_only || nonrt.device.is_null()
        {
            return;
        }
        let n = &*(*notif).Anonymous.audioSystemEffectsPropertyChange;
        if n.propertyStoreContext != CONTEXT_GUID {
            return;
        }
        if n.propertyStoreType == AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_VOLATILE {
            // Our own heartbeat/meters writes.
            return;
        }
        if n.propertyStoreType != AUDIO_SYSTEMEFFECTS_PROPERTYSTORE_TYPE_USER {
            return;
        }
        let ep = n
            .propertyStore
            .as_ref()
            .map_or(null_mut(), Interface::as_raw);
        let _ = ep;
        let endpoint = n.endpoint.as_ref().map_or(null_mut(), Interface::as_raw);
        if !same_endpoint(shared, &nonrt, endpoint) {
            return;
        }
        refresh_from_device(shared, &mut nonrt);
        write_heartbeat(shared, &nonrt);
    }));
}

// ---- Vtables -----------------------------------------------------------------------------------

static VT_APO: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: deleg_unknown::<{ offset_of!(RenderApo, vtbl_apo) }>(),
    Reset: apo_reset,
    GetLatency: apo_get_latency,
    GetRegistrationProperties: apo_get_reg_props,
    Initialize: apo_initialize,
    IsInputFormatSupported: apo_is_in_fmt,
    IsOutputFormatSupported: apo_is_out_fmt,
    GetInputChannelCount: apo_in_chan,
};

static VT_RT: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: deleg_unknown::<{ offset_of!(RenderApo, vtbl_rt) }>(),
    APOProcess: rt_process,
    CalcInputFrames: rt_calc_in,
    CalcOutputFrames: rt_calc_out,
};

static VT_CFG: IAudioProcessingObjectConfiguration_Vtbl =
    IAudioProcessingObjectConfiguration_Vtbl {
        base__: deleg_unknown::<{ offset_of!(RenderApo, vtbl_cfg) }>(),
        LockForProcess: cfg_lock,
        UnlockForProcess: cfg_unlock,
    };

static VT_FX3: IAudioSystemEffects3_Vtbl = IAudioSystemEffects3_Vtbl {
    base__: IAudioSystemEffects2_Vtbl {
        base__: IAudioSystemEffects_Vtbl {
            base__: deleg_unknown::<{ offset_of!(RenderApo, vtbl_fx3) }>(),
        },
        GetEffectsList: fx2_get_effects,
    },
    GetControllableSystemEffectsList: fx3_get_controllable,
    SetAudioSystemEffectState: fx3_set_state,
};

static VT_NOTIF: IAudioProcessingObjectNotifications_Vtbl =
    IAudioProcessingObjectNotifications_Vtbl {
        base__: deleg_unknown::<{ offset_of!(RenderApo, vtbl_notif) }>(),
        GetApoNotificationRegistrationInfo: notif_reg_info,
        HandleNotification: notif_handle,
    };

static VT_INNER: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: inner_qi,
    AddRef: inner_add_ref,
    Release: inner_release,
};

// ================================================================================================
// Class Factory
// ================================================================================================

#[repr(C)]
struct Factory {
    vtbl: *const IClassFactory_Vtbl,
    ref_count: AtomicU32,
    capture: bool,
}

unsafe extern "system" fn fac_qi(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { *iid };
    if iid == IUnknown::IID || iid == IClassFactory::IID {
        unsafe {
            (*(this.cast::<Factory>()))
                .ref_count
                .fetch_add(1, Ordering::Relaxed);
            *ppv = this;
        }
        S_OK
    } else {
        unsafe { *ppv = null_mut() };
        E_NOINTERFACE
    }
}

unsafe extern "system" fn fac_add_ref(this: *mut c_void) -> u32 {
    unsafe {
        (*(this.cast::<Factory>()))
            .ref_count
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn fac_release(this: *mut c_void) -> u32 {
    let f = this.cast::<Factory>();
    let prev = unsafe { (*f).ref_count.fetch_sub(1, Ordering::AcqRel) };
    if prev == 1 {
        unsafe { drop(Box::from_raw(f)) };
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn fac_create(
    this: *mut c_void,
    punk_outer: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    guard_hr(|| unsafe {
        if (*this.cast::<Factory>()).capture {
            return capture::create_instance(punk_outer, riid, ppv);
        }
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        *ppv = null_mut();
        let riid = *riid;
        if !punk_outer.is_null() {
            if riid != IUnknown::IID {
                return CLASS_E_NOAGGREGATION;
            }
            let Ok(apo) = RenderApo::try_new(punk_outer) else {
                return E_OUTOFMEMORY;
            };
            *ppv = &raw mut (*apo).vtbl_inner as *mut c_void;
            S_OK
        } else {
            let Ok(apo) = RenderApo::try_new(null_mut()) else {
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

unsafe extern "system" fn fac_lock(_t: *mut c_void, lock: BOOL) -> HRESULT {
    if lock.as_bool() {
        SERVER_LOCKS.fetch_add(1, Ordering::Relaxed);
    } else {
        SERVER_LOCKS.fetch_sub(1, Ordering::Relaxed);
    }
    S_OK
}

static VT_FACTORY: IClassFactory_Vtbl = IClassFactory_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: fac_qi,
        AddRef: fac_add_ref,
        Release: fac_release,
    },
    CreateInstance: fac_create,
    LockServer: fac_lock,
};

// ================================================================================================
// DLL Exports
// ================================================================================================

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    guard_hr(|| unsafe {
        if ppv.is_null() {
            return E_POINTER;
        }
        *ppv = null_mut();
        if rclsid.is_null() || riid.is_null() {
            return E_POINTER;
        }
        let capture = if *rclsid == CLSID_CROSSFX_RENDER_APO {
            false
        } else if *rclsid == CLSID_CROSSFX_CAPTURE_APO {
            true
        } else {
            return CLASS_E_CLASSNOTAVAILABLE;
        };
        let factory = Box::into_raw(Box::new(Factory {
            vtbl: &VT_FACTORY,
            ref_count: AtomicU32::new(1),
            capture,
        }));
        let hr = fac_qi(factory.cast::<c_void>(), riid, ppv);
        fac_release(factory.cast::<c_void>());
        hr
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    let live = LIVE.load(Ordering::Acquire);
    let locks = SERVER_LOCKS.load(Ordering::Acquire);
    let threads = THREADS_ALIVE.load(Ordering::Acquire);
    if live == 0 && locks == 0 && threads == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

pub(crate) fn copy_wide(dst: &mut [u16; 256], text: &str) {
    for (slot, unit) in dst
        .iter_mut()
        .zip(text.encode_utf16().chain(core::iter::once(0)))
    {
        *slot = unit;
    }
}

const _: () = assert!(APO_FLAG_DEFAULT.0 == 0x0E);
const _: () = assert!(APO_LEASE_MS >= 1_000);

#[cfg(test)]
mod clock_tests {
    use super::*;
    use crossfx_core::apo::ApoProbeArm;
    use crossfx_core::calibration::{Listening, ProbeSound};

    #[test]
    fn a_clock_set_back_behind_the_lock_does_not_refuse_every_test_sound() {
        const HOUR: u64 = 3600 * 10_000_000;
        let shared = Shared::new();
        let mut nonrt = shared.non_rt.lock().unwrap();
        let arm = |id| ApoProbeArm {
            id,
            generation: 1,
            sound: ProbeSound::Front,
            listening: Listening::Speakers,
            step: 0,
            volume_db: 0.0,
        };

        // Locked an hour "from now": the clock was set back since.
        let before = now_filetime();
        nonrt.locked_at = before + HOUR;
        assert!(!arm(before).may_start(before, nonrt.locked_at));
        refresh_from_device(&shared, &mut nonrt);
        let now = now_filetime();
        assert!(arm(now).may_start(now, nonrt.locked_at));
        assert!(
            !arm(before - 1).may_start(now, nonrt.locked_at),
            "a sound asked for before the clock was set back stays unplayed"
        );

        // A lock in the past is left alone.
        nonrt.locked_at = before - HOUR;
        refresh_from_device(&shared, &mut nonrt);
        assert_eq!(nonrt.locked_at, before - HOUR);
    }
}

#[cfg(test)]
mod selection_tests {
    use super::choose_collection_index;

    #[test]
    fn single_keyed_item_wins_otherwise_last_item() {
        assert_eq!(choose_collection_index(&[1], 3), 1);
        assert_eq!(choose_collection_index(&[], 3), 2);
        assert_eq!(choose_collection_index(&[0, 2], 3), 2);
        assert_eq!(choose_collection_index(&[0, 1], 3), 2);
        assert_eq!(choose_collection_index(&[], 0), 0);
    }
}
