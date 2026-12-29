//! Safe interface to the RTL-SDR Blog driver.

mod ffi;
mod link;
mod tuning;

pub use link::LinkReport;
pub use tuning::SAMPLE_RATE;

// The C library calls libusb. This line links it.
use libusb1_sys as _;

use link::LinkMonitor;
use std::error::Error;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fmt;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Bytes in one block of samples: 13.7 ms at 2.4 MS/s.
pub const BLOCK_LEN: usize = 65_536;
/// Blocks that the USB driver holds at the same time.
const USB_BLOCKS: u32 = 16;
/// Blocks that can wait for the program: approximately 1.7 s.
const QUEUE_BLOCKS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// A function of the driver gave an error code.
    Driver { function: &'static str, code: i32 },
    /// The dongle does not send data. Usually, it was disconnected.
    Disconnected,
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Driver {
                function: "open",
                code,
            } => {
                // These are error codes of libusb.
                let reason = match code {
                    -3 => "no permission (on Linux, install the udev rule)",
                    -6 => "a different program uses the dongle",
                    -12 => "the WinUSB driver is not installed (use Zadig)",
                    _ => "connect the dongle again",
                };
                write!(f, "cannot open the RTL-SDR dongle: {reason} (code {code})")
            }
            Self::Driver { function, code } => {
                write!(f, "RTL-SDR error in '{function}' (code {code})")
            }
            Self::Disconnected => write!(f, "the RTL-SDR dongle does not send data"),
        }
    }
}

impl Error for DeviceError {}

fn check(function: &'static str, code: c_int) -> Result<(), DeviceError> {
    if code < 0 {
        Err(DeviceError::Driver { function, code })
    } else {
        Ok(())
    }
}

/// A connected dongle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub index: u32,
    pub name: String,
    pub manufacturer: String,
    pub product: String,
    pub serial: String,
}

/// All connected dongles.
pub fn devices() -> Vec<DeviceInfo> {
    // SAFETY: this function has no conditions.
    let count = unsafe { ffi::rtlsdr_get_device_count() };
    (0..count)
        .map(|index| {
            // The library writes at most 256 bytes with a zero at the end. If it cannot read the
            // texts, the buffers stay empty.
            let mut buffers = [[0 as c_char; 257]; 3];
            let [manufacturer, product, serial] = &mut buffers;
            // SAFETY: the index is valid, and the buffers are sufficiently long.
            let name = unsafe {
                ffi::rtlsdr_get_device_usb_strings(
                    index,
                    manufacturer.as_mut_ptr(),
                    product.as_mut_ptr(),
                    serial.as_mut_ptr(),
                );
                CStr::from_ptr(ffi::rtlsdr_get_device_name(index))
            };
            let [manufacturer, product, serial] = buffers.map(|buffer| {
                let bytes = buffer.map(|c| c as u8);
                CStr::from_bytes_until_nul(&bytes)
                    .map(|text| text.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            DeviceInfo {
                index,
                name: name.to_string_lossy().into_owned(),
                manufacturer,
                product,
                serial,
            }
        })
        .collect()
}

/// Closes the device when the last user stops.
#[derive(Debug)]
struct Handle(*mut ffi::RtlSdrDev);

// SAFETY: libusb permits calls from different threads. The driver changes its internal data only
// in the control functions, and `Device` calls them only with `&mut self`. The reading thread
// uses separate data.
unsafe impl Send for Handle {}
// SAFETY: see above.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the pointer is valid, and there are no other users.
        unsafe { ffi::rtlsdr_close(self.0) };
    }
}

/// Samples from the driver.
struct Block {
    index: u64,
    arrival: Instant,
    bytes: Vec<u8>,
}

/// Data for the callback of the reading thread.
struct Queue {
    sender: SyncSender<Block>,
    /// Number of blocks from the driver.
    blocks: Arc<AtomicU64>,
    lost_blocks: Arc<AtomicU64>,
}

unsafe extern "C" fn receive(buffer: *mut u8, len: u32, context: *mut c_void) {
    // SAFETY: `context` is the `Queue` of the reading thread, which exists during all calls. The
    // driver gives a valid buffer.
    let (queue, data) = unsafe {
        (
            &*context.cast::<Queue>(),
            std::slice::from_raw_parts(buffer, len as usize),
        )
    };
    // This function must not wait, because the driver would then lose samples.
    let block = Block {
        index: queue.blocks.fetch_add(1, Ordering::Relaxed),
        arrival: Instant::now(),
        bytes: data.to_vec(),
    };
    if let Err(TrySendError::Full(_)) = queue.sender.try_send(block) {
        queue.lost_blocks.fetch_add(1, Ordering::Relaxed);
    }
}

/// An open dongle that receives continuously.
#[derive(Debug)]
pub struct Device {
    handle: Arc<Handle>,
    /// Gains in units of 0.1 dB.
    gains: Vec<c_int>,
    blocks: Receiver<Block>,
    /// Number of blocks from the driver.
    block_count: Arc<AtomicU64>,
    lost_blocks: Arc<AtomicU64>,
    link: LinkMonitor,
    /// Lost blocks before the start of `link`.
    lost_before: u64,
    thread: Option<JoinHandle<()>>,
}

impl Device {
    /// Opens a dongle and starts it with [`SAMPLE_RATE`]. All automatic gain controls are off, because the level
    /// measurement needs a known gain.
    pub fn open(index: u32, frequency: u32) -> Result<Self, DeviceError> {
        let mut device = ptr::null_mut();
        // SAFETY: the pointer is valid. After an error, the library frees the device.
        check("open", unsafe { ffi::rtlsdr_open(&mut device, index) })?;
        let handle = Arc::new(Handle(device));

        // SAFETY: the device is valid. The first call gives the number of gains, and the second
        // call writes this number of values.
        let gains = unsafe {
            let count = ffi::rtlsdr_get_tuner_gains(device, ptr::null_mut());
            let mut gains = vec![0; count.max(0) as usize];
            ffi::rtlsdr_get_tuner_gains(device, gains.as_mut_ptr());
            gains
        };
        // SAFETY: the device is valid.
        unsafe {
            // The frequency is first, because the driver tunes to 0 Hz if it sets the sample
            // rate without a frequency.
            check("frequency", ffi::rtlsdr_set_center_freq(device, frequency))?;
            check(
                "sample rate",
                ffi::rtlsdr_set_sample_rate(device, SAMPLE_RATE),
            )?;
            check("AGC", ffi::rtlsdr_set_agc_mode(device, 0))?;
            check("gain mode", ffi::rtlsdr_set_tuner_gain_mode(device, 1))?;
            check("reset", ffi::rtlsdr_reset_buffer(device))?;
        }

        let (sender, blocks) = sync_channel(QUEUE_BLOCKS);
        let block_count = Arc::new(AtomicU64::new(0));
        let lost_blocks = Arc::new(AtomicU64::new(0));
        let queue = Queue {
            sender,
            blocks: Arc::clone(&block_count),
            lost_blocks: Arc::clone(&lost_blocks),
        };
        let thread_handle = Arc::clone(&handle);
        let thread = thread::spawn(move || {
            let context = ptr::from_ref(&queue).cast_mut().cast();
            // SAFETY: the device and the queue exist until this function returns.
            unsafe {
                ffi::rtlsdr_read_async(
                    thread_handle.0,
                    receive,
                    context,
                    USB_BLOCKS,
                    BLOCK_LEN as u32,
                );
            }
        });
        Ok(Self {
            handle,
            gains,
            blocks,
            block_count,
            lost_blocks,
            link: LinkMonitor::default(),
            lost_before: 0,
            thread: Some(thread),
        })
    }

    /// Available gains in units of 0.1 dB, from the lowest to the highest.
    pub fn gains(&self) -> &[i32] {
        &self.gains
    }

    /// True for the tuners R820T, R820T2 and R828D.
    fn has_rafael_tuner(&self) -> bool {
        // SAFETY: the device is valid.
        let tuner = unsafe { ffi::rtlsdr_get_tuner_type(self.handle.0) };
        matches!(tuner, 5 | 6)
    }

    /// Sets the center frequency in Hz. Gives the real frequency, which is different because the
    /// tuner has steps.
    pub fn set_frequency(&mut self, frequency: u32) -> Result<f64, DeviceError> {
        // SAFETY: the device is valid.
        let code = unsafe { ffi::rtlsdr_set_center_freq(self.handle.0, frequency) };
        check("frequency", code)?;
        Ok(if self.has_rafael_tuner() {
            tuning::real_center(frequency)
        } else {
            f64::from(frequency)
        })
    }

    /// Sets one of the values of [`Self::gains`].
    pub fn set_gain(&mut self, gain: i32) -> Result<(), DeviceError> {
        // SAFETY: the device is valid.
        let code = unsafe { ffi::rtlsdr_set_tuner_gain(self.handle.0, gain) };
        check("gain", code)
    }

    /// Supplies 4.5 V to the antenna connector.
    pub fn set_bias_tee(&mut self, on: bool) -> Result<(), DeviceError> {
        // SAFETY: the device is valid.
        let code = unsafe { ffi::rtlsdr_set_bias_tee(self.handle.0, c_int::from(on)) };
        check("bias tee", code)
    }

    /// Waits for the next block of interleaved 8-bit I/Q samples.
    pub fn read(&mut self) -> Result<Vec<u8>, DeviceError> {
        const TIMEOUT: Duration = Duration::from_secs(3);
        let block = self
            .blocks
            .recv_timeout(TIMEOUT)
            .map_err(|_| DeviceError::Disconnected)?;
        Ok(self.accept(block))
    }

    fn accept(&mut self, block: Block) -> Vec<u8> {
        let newest = self.block_count.load(Ordering::Relaxed);
        let waiting = newest.saturating_sub(block.index + 1);
        self.link.add(block.index, block.arrival, waiting);
        block.bytes
    }

    /// Removes all blocks that wait in the queue.
    pub fn discard_waiting(&mut self) {
        while let Ok(block) = self.blocks.try_recv() {
            self.accept(block);
        }
    }

    /// Sends a counter instead of the signal, to find lost samples: each byte is higher by one than
    /// the byte before it.
    pub fn set_test_mode(&mut self, on: bool) -> Result<(), DeviceError> {
        // SAFETY: the device is valid.
        let code = unsafe { ffi::rtlsdr_set_testmode(self.handle.0, c_int::from(on)) };
        check("test mode", code)
    }

    /// Quality of the USB connection since the start or the last call of [`Self::reset_link`].
    pub fn link(&self) -> LinkReport {
        let lost = self.lost_blocks() - self.lost_before;
        self.link.report(QUEUE_BLOCKS as u64, lost)
    }

    pub fn reset_link(&mut self) {
        self.link = LinkMonitor::default();
        self.lost_before = self.lost_blocks();
    }

    /// Number of blocks that were lost, because the program was too slow.
    pub fn lost_blocks(&self) -> u64 {
        self.lost_blocks.load(Ordering::Relaxed)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // The driver ignores this call if the thread has not started to read yet.
            while !thread.is_finished() {
                // SAFETY: the device is valid.
                unsafe { ffi::rtlsdr_cancel_async(self.handle.0) };
                thread::sleep(Duration::from_millis(10));
            }
            // A panic in that thread is not possible, and there is no result.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_device_gives_an_error() {
        // The number of devices is not important, but this index is never valid.
        let _ = devices();
        assert!(Device::open(1000, 100_000_000).is_err());
    }
}
