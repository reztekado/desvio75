//! The functions of the C library that this crate uses.

use std::ffi::{c_char, c_int, c_void};

/// Device of the C library.
#[repr(C)]
pub struct RtlSdrDev {
    _private: [u8; 0],
}

pub type ReadCallback = unsafe extern "C" fn(buffer: *mut u8, len: u32, context: *mut c_void);

unsafe extern "C" {
    pub fn rtlsdr_get_device_count() -> u32;
    pub fn rtlsdr_get_device_name(index: u32) -> *const c_char;
    pub fn rtlsdr_get_device_usb_strings(
        index: u32,
        manufacturer: *mut c_char,
        product: *mut c_char,
        serial: *mut c_char,
    ) -> c_int;
    pub fn rtlsdr_open(device: *mut *mut RtlSdrDev, index: u32) -> c_int;
    pub fn rtlsdr_close(device: *mut RtlSdrDev) -> c_int;
    pub fn rtlsdr_set_center_freq(device: *mut RtlSdrDev, frequency: u32) -> c_int;
    pub fn rtlsdr_get_tuner_type(device: *mut RtlSdrDev) -> c_int;
    pub fn rtlsdr_get_tuner_gains(device: *mut RtlSdrDev, gains: *mut c_int) -> c_int;
    pub fn rtlsdr_set_tuner_gain(device: *mut RtlSdrDev, gain: c_int) -> c_int;
    pub fn rtlsdr_set_tuner_gain_mode(device: *mut RtlSdrDev, manual: c_int) -> c_int;
    pub fn rtlsdr_set_sample_rate(device: *mut RtlSdrDev, rate: u32) -> c_int;
    pub fn rtlsdr_set_agc_mode(device: *mut RtlSdrDev, on: c_int) -> c_int;
    pub fn rtlsdr_set_testmode(device: *mut RtlSdrDev, on: c_int) -> c_int;
    pub fn rtlsdr_set_bias_tee(device: *mut RtlSdrDev, on: c_int) -> c_int;
    pub fn rtlsdr_reset_buffer(device: *mut RtlSdrDev) -> c_int;
    pub fn rtlsdr_read_async(
        device: *mut RtlSdrDev,
        callback: ReadCallback,
        context: *mut c_void,
        buffer_count: u32,
        buffer_len: u32,
    ) -> c_int;
    pub fn rtlsdr_cancel_async(device: *mut RtlSdrDev) -> c_int;
}
