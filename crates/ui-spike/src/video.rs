use std::ffi::{CString, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rsmpeg::avcodec::{AVCodec, AVCodecContext};
use rsmpeg::avformat::AVFormatContextInput;
use rsmpeg::avutil::{AVFrame, AVHWDeviceContext};
use rsmpeg::error::RsmpegError;
use rsmpeg::ffi;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
use windows::core::Interface;

use crate::surface::{Surface, Target};

pub type Failure = Box<dyn std::error::Error>;

const LATE: Duration = Duration::from_micros(16_667);

pub type MakeTarget =
    Box<dyn FnOnce(&ID3D11Device, (u32, u32)) -> Result<Box<dyn Target>, Failure> + Send>;

#[derive(Debug)]
pub struct Player {
    window: Option<HWND>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn in_window(window: HWND, file: String) -> Self {
        let handle = window.0 as isize;
        let target: MakeTarget = Box::new(move |device, size| {
            Ok(Box::new(Surface::new(
                device,
                HWND(handle as *mut c_void),
                size,
            )?))
        });
        Self::start(Some(window), file, None, target)
    }

    pub fn start(
        window: Option<HWND>,
        file: String,
        adapter: Option<u32>,
        target: MakeTarget,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            if let Err(error) = play(&file, adapter, target, &stopped) {
                println!("video: error {error}");
            }
        });
        Self {
            window,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        if let Some(window) = self.window {
            // SAFETY: the child window was created by this thread and its swapchain is released.
            unsafe { DestroyWindow(window) }.ok();
        }
    }
}

unsafe extern "C" fn pick_d3d11(
    _context: *mut ffi::AVCodecContext,
    mut formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    // SAFETY: FFmpeg passes a list that ends with AV_PIX_FMT_NONE.
    unsafe {
        while *formats != ffi::AV_PIX_FMT_NONE {
            if *formats == ffi::AV_PIX_FMT_D3D11 {
                return *formats;
            }
            formats = formats.add(1);
        }
    }
    ffi::AV_PIX_FMT_NONE
}

fn device_of(context: &AVHWDeviceContext) -> Option<ID3D11Device> {
    // SAFETY: AVD3D11VADeviceContext starts with its ID3D11Device pointer.
    unsafe {
        let raw = (*(context.data as *mut ffi::AVHWDeviceContext)).hwctx;
        ID3D11Device::from_raw_borrowed(&*raw.cast::<*mut c_void>()).cloned()
    }
}

#[derive(Default)]
struct Pace {
    start: Option<(Instant, f64)>,
    shown: u32,
    late: u32,
    worst: Duration,
}

impl Pace {
    fn wait(&mut self, at: f64) -> bool {
        let (start, first) = *self.start.get_or_insert((Instant::now(), at));
        let due = start + Duration::from_secs_f64((at - first).max(0.0));
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
            return true;
        }
        self.worst = self.worst.max(now - due);
        now - due < LATE
    }
}

fn play(
    file: &str,
    adapter: Option<u32>,
    make_target: MakeTarget,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    let mut input = AVFormatContextInput::open(&CString::new(file)?)?;
    let (index, mut context, time_base) = {
        let (index, stream) = input
            .streams()
            .iter()
            .enumerate()
            .find(|(_, stream)| stream.codecpar().codec_type == ffi::AVMEDIA_TYPE_VIDEO)
            .ok_or("no video stream")?;
        let parameters = stream.codecpar();
        let codec = AVCodec::find_decoder(parameters.codec_id).ok_or("no decoder")?;
        let mut context = AVCodecContext::new(&codec);
        context.apply_codecpar(&parameters)?;
        let base = f64::from(stream.time_base.num) / f64::from(stream.time_base.den.max(1));
        (index as i32, context, base)
    };
    let adapter = adapter
        .map(|index| CString::new(index.to_string()))
        .transpose()?;
    let hardware =
        AVHWDeviceContext::create(ffi::AV_HWDEVICE_TYPE_D3D11VA, adapter.as_deref(), None, 0)?;
    let device = device_of(&hardware).ok_or("no Direct3D 11 device")?;
    context.set_hw_device_ctx(hardware);
    context.set_get_format(Some(pick_d3d11));
    context.open(None)?;
    let mut target = make_target(&device, (context.width as u32, context.height as u32))?;
    let mut pace = Pace::default();
    while !stop.load(Ordering::Relaxed) {
        let packet = input.read_packet()?;
        if packet
            .as_ref()
            .is_some_and(|packet| packet.stream_index != index)
        {
            continue;
        }
        context.send_packet(packet.as_ref())?;
        loop {
            match context.receive_frame() {
                Ok(frame) => show(&frame, target.as_mut(), time_base, &mut pace)?,
                Err(RsmpegError::DecoderDrainError | RsmpegError::DecoderFlushedError) => break,
                Err(error) => return Err(error.into()),
            }
        }
        if packet.is_none() {
            break;
        }
    }
    let seconds = pace
        .start
        .map_or(0.0, |(start, _)| start.elapsed().as_secs_f64());
    println!(
        "video: {seconds:.1} s, {} shown, {} late and skipped, worst delay {:.1} ms, {:?} reached the screen",
        pace.shown,
        pace.late,
        pace.worst.as_secs_f64() * 1000.0,
        target.displayed()
    );
    Ok(())
}

fn show(
    frame: &AVFrame,
    target: &mut dyn Target,
    time_base: f64,
    pace: &mut Pace,
) -> Result<(), Failure> {
    if frame.format != ffi::AV_PIX_FMT_D3D11 {
        return Err("software decoding".into());
    }
    // SAFETY: for AV_PIX_FMT_D3D11, data[0] is a texture owned by the frame, data[1] its slice.
    let texture = unsafe {
        ID3D11Texture2D::from_raw_borrowed(&*(&raw const frame.data[0]).cast::<*mut c_void>())
    }
    .ok_or("frame without texture")?;
    if !pace.wait(frame.best_effort_timestamp as f64 * time_base) {
        pace.late += 1;
        return Ok(());
    }
    target.show(texture, frame.data[1] as usize as u32)?;
    pace.shown += 1;
    Ok(())
}
