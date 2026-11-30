//! Raw bindings to librtlsdr (RTL-SDR Blog fork, needed for the V4).
#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_void};

#[repr(C)]
pub struct rtlsdr_dev {
    _private: [u8; 0],
}

pub type rtlsdr_dev_t = *mut rtlsdr_dev;

pub type rtlsdr_read_async_cb_t =
    Option<unsafe extern "C" fn(buf: *mut u8, len: u32, ctx: *mut c_void)>;

#[link(name = "rtlsdr")]
extern "C" {
    pub fn rtlsdr_get_device_count() -> u32;
    pub fn rtlsdr_get_device_name(index: u32) -> *const c_char;
    pub fn rtlsdr_get_device_usb_strings(
        index: u32,
        manufact: *mut c_char,
        product: *mut c_char,
        serial: *mut c_char,
    ) -> c_int;

    pub fn rtlsdr_open(dev: *mut rtlsdr_dev_t, index: u32) -> c_int;
    pub fn rtlsdr_close(dev: rtlsdr_dev_t) -> c_int;

    pub fn rtlsdr_set_center_freq(dev: rtlsdr_dev_t, freq: u32) -> c_int;
    pub fn rtlsdr_get_center_freq(dev: rtlsdr_dev_t) -> u32;
    pub fn rtlsdr_set_freq_correction(dev: rtlsdr_dev_t, ppm: c_int) -> c_int;
    pub fn rtlsdr_get_tuner_type(dev: rtlsdr_dev_t) -> c_int;
    pub fn rtlsdr_get_tuner_gains(dev: rtlsdr_dev_t, gains: *mut c_int) -> c_int;
    pub fn rtlsdr_set_tuner_gain(dev: rtlsdr_dev_t, gain: c_int) -> c_int;
    pub fn rtlsdr_set_tuner_gain_mode(dev: rtlsdr_dev_t, manual: c_int) -> c_int;
    pub fn rtlsdr_set_agc_mode(dev: rtlsdr_dev_t, on: c_int) -> c_int;
    pub fn rtlsdr_set_sample_rate(dev: rtlsdr_dev_t, rate: u32) -> c_int;
    pub fn rtlsdr_get_sample_rate(dev: rtlsdr_dev_t) -> u32;
    pub fn rtlsdr_set_bias_tee(dev: rtlsdr_dev_t, on: c_int) -> c_int;

    pub fn rtlsdr_reset_buffer(dev: rtlsdr_dev_t) -> c_int;
    pub fn rtlsdr_read_async(
        dev: rtlsdr_dev_t,
        cb: rtlsdr_read_async_cb_t,
        ctx: *mut c_void,
        buf_num: u32,
        buf_len: u32,
    ) -> c_int;
    pub fn rtlsdr_cancel_async(dev: rtlsdr_dev_t) -> c_int;
    pub fn rtlsdr_read_sync(
        dev: rtlsdr_dev_t,
        buf: *mut c_void,
        len: c_int,
        n_read: *mut c_int,
    ) -> c_int;
}
