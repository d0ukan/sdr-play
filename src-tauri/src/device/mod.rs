//! Safe wrapper around librtlsdr.

mod ffi;

use serde::Serialize;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub index: u32,
    pub name: String,
    pub manufacturer: String,
    pub product: String,
    pub serial: String,
}

pub fn list_devices() -> Vec<DeviceInfo> {
    let count = unsafe { ffi::rtlsdr_get_device_count() };
    (0..count)
        .map(|index| {
            let name = unsafe { cstr(ffi::rtlsdr_get_device_name(index)) };
            let mut m = [0 as c_char; 256];
            let mut p = [0 as c_char; 256];
            let mut s = [0 as c_char; 256];
            let ok = unsafe {
                ffi::rtlsdr_get_device_usb_strings(
                    index,
                    m.as_mut_ptr(),
                    p.as_mut_ptr(),
                    s.as_mut_ptr(),
                )
            } == 0;
            let (manufacturer, product, serial) = if ok {
                unsafe { (cstr(m.as_ptr()), cstr(p.as_ptr()), cstr(s.as_ptr())) }
            } else {
                Default::default()
            };
            DeviceInfo {
                index,
                name,
                manufacturer,
                product,
                serial,
            }
        })
        .collect()
}

unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

fn check(op: &str, rc: c_int) -> Result<(), String> {
    if rc < 0 {
        Err(format!("{op} failed (rc={rc})"))
    } else {
        Ok(())
    }
}

/// An open RTL-SDR device. Closed on drop.
pub struct RtlSdr {
    dev: ffi::rtlsdr_dev_t,
}

// The handle is only ever used from one thread at a time (moved into the reader thread).
unsafe impl Send for RtlSdr {}

impl RtlSdr {
    pub fn open(index: u32) -> Result<Self, String> {
        let mut dev: ffi::rtlsdr_dev_t = std::ptr::null_mut();
        let rc = unsafe { ffi::rtlsdr_open(&mut dev, index) };
        if rc < 0 || dev.is_null() {
            return Err(format!(
                "cannot open device {index} (rc={rc}); is it in use by another program, and is the WinUSB driver installed?"
            ));
        }
        Ok(Self { dev })
    }

    pub fn tuner_name(&self) -> &'static str {
        match unsafe { ffi::rtlsdr_get_tuner_type(self.dev) } {
            1 => "E4000",
            2 => "FC0012",
            3 => "FC0013",
            4 => "FC2580",
            5 => "R820T",
            6 => "R828D",
            _ => "unknown",
        }
    }

    /// Supported tuner gains in tenths of a dB.
    pub fn tuner_gains(&self) -> Vec<i32> {
        let n = unsafe { ffi::rtlsdr_get_tuner_gains(self.dev, std::ptr::null_mut()) };
        if n <= 0 {
            return Vec::new();
        }
        let mut gains = vec![0 as c_int; n as usize];
        unsafe { ffi::rtlsdr_get_tuner_gains(self.dev, gains.as_mut_ptr()) };
        gains
    }

    pub fn set_sample_rate(&mut self, rate: u32) -> Result<(), String> {
        check("set_sample_rate", unsafe {
            ffi::rtlsdr_set_sample_rate(self.dev, rate)
        })
    }

    pub fn sample_rate(&self) -> u32 {
        unsafe { ffi::rtlsdr_get_sample_rate(self.dev) }
    }

    pub fn set_center_freq(&mut self, hz: u32) -> Result<(), String> {
        check("set_center_freq", unsafe {
            ffi::rtlsdr_set_center_freq(self.dev, hz)
        })
    }

    pub fn center_freq(&self) -> u32 {
        unsafe { ffi::rtlsdr_get_center_freq(self.dev) }
    }

    pub fn set_ppm(&mut self, ppm: i32) -> Result<(), String> {
        let rc = unsafe { ffi::rtlsdr_set_freq_correction(self.dev, ppm) };
        // -2 means "already set to this value".
        if rc == -2 {
            return Ok(());
        }
        check("set_freq_correction", rc)
    }

    /// `None` = automatic gain; `Some(g)` = manual gain in tenths of a dB.
    pub fn set_gain(&mut self, gain: Option<i32>) -> Result<(), String> {
        match gain {
            None => {
                // Tuner AGC only. The RTL2832's digital AGC stays off: it rescales the
                // samples continuously, which pumps levels and hurts digital decoding.
                check("set_agc_mode", unsafe {
                    ffi::rtlsdr_set_agc_mode(self.dev, 0)
                })?;
                check("set_tuner_gain_mode", unsafe {
                    ffi::rtlsdr_set_tuner_gain_mode(self.dev, 0)
                })
            }
            Some(g) => {
                check("set_agc_mode", unsafe {
                    ffi::rtlsdr_set_agc_mode(self.dev, 0)
                })?;
                check("set_tuner_gain_mode", unsafe {
                    ffi::rtlsdr_set_tuner_gain_mode(self.dev, 1)
                })?;
                check("set_tuner_gain", unsafe {
                    ffi::rtlsdr_set_tuner_gain(self.dev, g)
                })
            }
        }
    }

    pub fn set_bias_tee(&mut self, on: bool) -> Result<(), String> {
        check("set_bias_tee", unsafe {
            ffi::rtlsdr_set_bias_tee(self.dev, on as c_int)
        })
    }

    pub fn reset_buffer(&mut self) -> Result<(), String> {
        check("reset_buffer", unsafe {
            ffi::rtlsdr_reset_buffer(self.dev)
        })
    }

    /// Blocking read of interleaved unsigned 8-bit I/Q. `buf.len()` must be a multiple of 512.
    pub fn read_sync(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let mut n: c_int = 0;
        let rc = unsafe {
            ffi::rtlsdr_read_sync(
                self.dev,
                buf.as_mut_ptr().cast(),
                buf.len() as c_int,
                &mut n,
            )
        };
        check("read_sync", rc)?;
        Ok(n as usize)
    }
}

/// Raw device pointer shared with the streaming thread. librtlsdr allows control
/// calls (tuning, gain) from one thread while another runs `read_async`.
#[derive(Clone, Copy)]
struct DevPtr(ffi::rtlsdr_dev_t);
unsafe impl Send for DevPtr {}

struct AsyncCtx {
    tx: SyncSender<Vec<u8>>,
    dropped: Arc<AtomicU64>,
}

unsafe extern "C" fn on_async_block(buf: *mut u8, len: u32, ctx: *mut c_void) {
    let ctx = &*(ctx as *const AsyncCtx);
    let data = std::slice::from_raw_parts(buf, len as usize).to_vec();
    if ctx.tx.try_send(data).is_err() {
        // Consumer fell behind: count it instead of stalling the USB transfers.
        ctx.dropped.fetch_add(len as u64 / 2, Ordering::Relaxed);
    }
}

/// Continuous I/Q stream from a dedicated USB thread (`rtlsdr_read_async`).
///
/// Unlike `read_sync` from the processing thread, the device is serviced with many
/// queued transfers, so short processing pauses never lose samples. Dropping the
/// stream stops it; it must be dropped before the `RtlSdr` it came from.
pub struct IqStream {
    rx: Receiver<Vec<u8>>,
    dropped: Arc<AtomicU64>,
    dev: DevPtr,
    handle: Option<JoinHandle<()>>,
}

impl IqStream {
    /// Next block of interleaved u8 I/Q. `Err(Timeout)` if the device stalls,
    /// `Err(Disconnected)` if streaming ended (e.g. device unplugged).
    pub fn recv(&self, timeout: Duration) -> Result<Vec<u8>, RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    /// Complex samples discarded because the consumer could not keep up.
    pub fn dropped_samples(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for IqStream {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            // cancel_async is a no-op if read_async has not started yet, so repeat it
            // until the USB thread has actually returned.
            for _ in 0..100 {
                unsafe { ffi::rtlsdr_cancel_async(self.dev.0) };
                if h.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = h.join();
        }
    }
}

impl RtlSdr {
    /// Starts streaming. `buf_len` must be a multiple of 512 bytes; `queue` is the
    /// number of blocks buffered between the USB thread and the consumer.
    pub fn start_stream(
        &mut self,
        buf_num: u32,
        buf_len: u32,
        queue: usize,
    ) -> Result<IqStream, String> {
        self.reset_buffer()?;
        let (tx, rx) = mpsc::sync_channel(queue);
        let dropped = Arc::new(AtomicU64::new(0));
        let ctx = Box::new(AsyncCtx {
            tx,
            dropped: dropped.clone(),
        });
        let dev = DevPtr(self.dev);
        let handle = std::thread::Builder::new()
            .name("rtlsdr-usb".into())
            .spawn(move || {
                let dev = dev;
                let ctx_ptr = Box::into_raw(ctx);
                unsafe {
                    ffi::rtlsdr_read_async(
                        dev.0,
                        Some(on_async_block),
                        ctx_ptr.cast(),
                        buf_num,
                        buf_len,
                    );
                    // Returns after cancel_async or a USB error; dropping ctx closes the
                    // channel so the consumer sees Disconnected.
                    drop(Box::from_raw(ctx_ptr));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(IqStream {
            rx,
            dropped,
            dev,
            handle: Some(handle),
        })
    }
}

impl Drop for RtlSdr {
    fn drop(&mut self) {
        unsafe { ffi::rtlsdr_close(self.dev) };
    }
}
