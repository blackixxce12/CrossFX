//! Minimal COM `IAudioMediaType` used to suggest float32 formats from
//! `IsInputFormatSupported` / `IsOutputFormatSupported` with `S_FALSE` so Windows never counts
//! format negotiation as an APO failure.

use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::Media::Audio::Apo::{
    AUDIOMEDIATYPE_EQUAL_FORMAT_DATA, AUDIOMEDIATYPE_EQUAL_FORMAT_TYPES, IAudioMediaType,
    IAudioMediaType_Vtbl, UNCOMPRESSEDAUDIOFORMAT,
};
use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0};
use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

use crate::{LIVE, SUBTYPE_IEEE_FLOAT, uncompressed};

const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SPEAKER_FRONT_CENTER: u32 = 0x4;
const SPEAKER_STEREO: u32 = 0x3;

#[repr(C)]
struct Mt {
    vtbl: *const IAudioMediaType_Vtbl,
    rc: AtomicU32,
    wfx: WAVEFORMATEXTENSIBLE,
    fmt: UNCOMPRESSEDAUDIOFORMAT,
}

/// Allocate a float32 `IAudioMediaType` (caller owns 1 ref) for `S_FALSE` format suggestions.
pub(crate) fn new_float(channels: u32, rate: f32) -> *mut c_void {
    let mask = match channels {
        0 | 1 => SPEAKER_FRONT_CENTER,
        2 => SPEAKER_STEREO,
        _ => 0,
    };
    new_float_masked(channels, rate, mask)
}

/// [`new_float`] with the channel mask of the format it is suggested for.
pub(crate) fn new_float_masked(channels: u32, rate: f32, mask: u32) -> *mut c_void {
    let ch = channels.max(1);
    let rate_u32 = if rate.is_finite() && rate > 0.0 {
        rate.round() as u32
    } else {
        48_000
    };
    let align = (4 * ch).min(u16::MAX as u32) as u16;
    let wfx = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE,
            nChannels: ch.min(u16::MAX as u32) as u16,
            nSamplesPerSec: rate_u32,
            nAvgBytesPerSec: rate_u32.saturating_mul(u32::from(align)),
            nBlockAlign: align,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: mask,
        SubFormat: SUBTYPE_IEEE_FLOAT,
    };
    let fmt = UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: SUBTYPE_IEEE_FLOAT,
        dwSamplesPerFrame: ch,
        dwBytesPerSampleContainer: 4,
        dwValidBitsPerSample: 32,
        fFramesPerSecond: rate_u32 as f32,
        dwChannelMask: mask,
    };
    LIVE.fetch_add(1, Ordering::Relaxed);
    Box::into_raw(Box::new(Mt {
        vtbl: &VT_MT,
        rc: AtomicU32::new(1),
        wfx,
        fmt,
    }))
    .cast::<c_void>()
}

unsafe extern "system" fn mt_qi(
    this: *mut c_void,
    iid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if unsafe { *iid == IUnknown::IID || *iid == IAudioMediaType::IID } {
        unsafe {
            (*(this.cast::<Mt>())).rc.fetch_add(1, Ordering::Relaxed);
            *ppv = this;
        }
        S_OK
    } else {
        unsafe { *ppv = null_mut() };
        E_NOINTERFACE
    }
}

unsafe extern "system" fn mt_add_ref(this: *mut c_void) -> u32 {
    unsafe { (*(this.cast::<Mt>())).rc.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn mt_release(this: *mut c_void) -> u32 {
    let m = this.cast::<Mt>();
    let prev = unsafe { (*m).rc.fetch_sub(1, Ordering::AcqRel) };
    if prev == 1 {
        unsafe { drop(Box::from_raw(m)) };
        LIVE.fetch_sub(1, Ordering::Relaxed);
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn mt_is_compressed(_t: *mut c_void, p: *mut BOOL) -> HRESULT {
    if p.is_null() {
        return E_POINTER;
    }
    unsafe { *p = BOOL(0) };
    S_OK
}

unsafe extern "system" fn mt_is_equal(
    this: *mut c_void,
    other: *mut c_void,
    flags: *mut u32,
) -> HRESULT {
    if flags.is_null() {
        return E_POINTER;
    }
    let mine = unsafe { (*(this.cast::<Mt>())).fmt };
    let val = match unsafe { uncompressed(other) } {
        Some(o) if o.guidFormatType == mine.guidFormatType => {
            let same = o.dwSamplesPerFrame == mine.dwSamplesPerFrame
                && o.dwBytesPerSampleContainer == mine.dwBytesPerSampleContainer
                && o.dwValidBitsPerSample == mine.dwValidBitsPerSample
                && o.fFramesPerSecond == mine.fFramesPerSecond;
            AUDIOMEDIATYPE_EQUAL_FORMAT_TYPES
                | if same {
                    AUDIOMEDIATYPE_EQUAL_FORMAT_DATA
                } else {
                    0
                }
        }
        _ => 0,
    };
    unsafe { *flags = val };
    S_OK
}

unsafe extern "system" fn mt_get_audio_format(this: *mut c_void) -> *mut WAVEFORMATEX {
    unsafe { &raw mut (*(this.cast::<Mt>())).wfx.Format }
}

unsafe extern "system" fn mt_get_uncompressed(
    this: *mut c_void,
    p: *mut UNCOMPRESSEDAUDIOFORMAT,
) -> HRESULT {
    if p.is_null() {
        return E_POINTER;
    }
    unsafe { *p = (*(this.cast::<Mt>())).fmt };
    S_OK
}

static VT_MT: IAudioMediaType_Vtbl = IAudioMediaType_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: mt_qi,
        AddRef: mt_add_ref,
        Release: mt_release,
    },
    IsCompressedFormat: mt_is_compressed,
    IsEqual: mt_is_equal,
    GetAudioFormat: mt_get_audio_format,
    GetUncompressedAudioFormat: mt_get_uncompressed,
};
