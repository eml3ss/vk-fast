//! Native PipeWire (Linux), WASAPI (Windows) and Core Audio (macOS) output. Backend objects stay on their owning thread;
//! callers only hold a stop flag, a way to ask that thread for something and its join handle.
//! API references: pipewire-rs 0.10.1 stream/main-loop documentation and the
//! PipeWire raw-audio stream format contract. No ALSA/Pulse compatibility path.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// What the owner of a stream asks of the stream's thread, which sleeps
/// until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Stop,
    /// Whether the stream runs; while it does not, the device may sleep.
    Active(bool),
}

pub struct OutputStream {
    /// Read by the audio callbacks, which look at no channel.
    stop: Arc<AtomicBool>,
    /// Hands a request to the thread; false if it can never get there.
    ask: Box<dyn Fn(Request) -> bool + Send>,
    worker: Option<JoinHandle<()>>,
}

impl OutputStream {
    /// Lets the sound device sleep, or wakes it: an inactive stream asks for
    /// no audio. Only PipeWire does it; elsewhere the stream just runs.
    pub fn set_active(&self, active: bool) {
        (self.ask)(Request::Active(active));
    }

    /// A stream without a device or a thread. `asked` gets each `set_active`,
    /// and `None` when the stream closes.
    #[cfg(test)]
    pub(crate) fn fake(asked: impl Fn(Option<bool>) + Send + 'static) -> Self {
        Self {
            stop: Arc::default(),
            ask: Box::new(move |request| {
                asked(match request {
                    Request::Active(active) => Some(active),
                    Request::Stop => None,
                });
                true
            }),
            worker: None,
        }
    }
}

impl Drop for OutputStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let asked = (self.ask)(Request::Stop);
        if let Some(worker) = self.worker.take()
            // A thread that cannot be asked to stop is left behind, silent:
            // waiting for it would never end.
            && (asked || worker.is_finished())
        {
            let _ = worker.join();
        }
    }
}

/// Starts one native 48 kHz stereo F32 stream. The callback must fill its slice
/// without blocking. Success means the platform stream has started.
pub(crate) fn open(
    render: impl FnMut(&mut [f32]) + Send + 'static,
    on_error: impl Fn() + Send + Sync + 'static,
) -> Result<OutputStream, ()> {
    #[cfg(target_os = "linux")]
    {
        linux::open(render, on_error)
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "ios"))]
    {
        windows::open(render, on_error)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "windows",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        let _ = (render, on_error);
        Err(())
    }
}

mod route;
pub use route::{Route, route};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "ios", test))]
mod windows_channels;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "ios", test))]
mod windows_status;

/// CPAL output: WASAPI on Windows, Core Audio on macOS and iOS (same stream
/// code).
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "ios"))]
mod windows {
    use std::{
        sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        thread,
        time::{Duration, Instant},
    };

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::{
        windows_channels::ChannelMapper,
        windows_status::{self, Status},
        *,
    };

    const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
    const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(4);
    const START_INTERVAL: Duration = Duration::from_millis(20);
    const START_TIMEOUT: Duration = Duration::from_secs(3);
    const ROUTE_CHECK_INTERVAL: Duration = Duration::from_secs(1);
    /// WASAPI's default shared buffer is only ~10–20 ms, and a fully loaded
    /// CPU made the engine insert silence (crackles, stutter). 100 ms keeps
    /// pause and volume responsive. Core Audio keeps the device's own size.
    #[cfg(target_os = "windows")]
    const OUTPUT_BUFFER: cpal::BufferSize = cpal::BufferSize::Fixed(SAMPLE_RATE / 10);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    const OUTPUT_BUFFER: cpal::BufferSize = cpal::BufferSize::Default;
    #[cfg(target_os = "windows")]
    const LOG: &str = "wasapi";
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    const LOG: &str = "coreaudio";
    #[cfg(target_os = "windows")]
    const HOST: cpal::HostId = cpal::HostId::Wasapi;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    const HOST: cpal::HostId = cpal::HostId::CoreAudio;

    fn failure(stage: &str, error: cpal::Error) {
        crate::diagnostics::event(
            LOG,
            &format!(
                "{stage}: kind={:?} native={} detail={error}",
                error.kind(),
                windows_status::code_text(error.message().and_then(windows_status::native_code))
            ),
        );
    }

    fn failure_kind(kind: cpal::ErrorKind) -> u8 {
        match kind {
            cpal::ErrorKind::DeviceChanged
            | cpal::ErrorKind::Xrun
            | cpal::ErrorKind::RealtimeDenied => 0,
            cpal::ErrorKind::DeviceNotAvailable => 1,
            cpal::ErrorKind::StreamInvalidated => 2,
            cpal::ErrorKind::DeviceBusy => 3,
            cpal::ErrorKind::UnsupportedConfig => 4,
            cpal::ErrorKind::PermissionDenied => 5,
            cpal::ErrorKind::HostUnavailable => 7,
            cpal::ErrorKind::ResourceExhausted => 8,
            cpal::ErrorKind::UnsupportedOperation => 9,
            cpal::ErrorKind::InvalidInput => 10,
            cpal::ErrorKind::Other => 11,
            _ => 6,
        }
    }

    pub(super) fn open(
        render: impl FnMut(&mut [f32]) + Send + 'static,
        on_error: impl Fn() + Send + Sync + 'static,
    ) -> Result<OutputStream, ()> {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let (stop_sender, stop_receiver) = mpsc::channel();
        let worker = thread::Builder::new()
            .name(format!("vk-{LOG}"))
            .spawn(move || {
                if run(render, on_error, worker_stop, &stop_receiver, &sender).is_err() {
                    let _ = sender.try_send(Err(()));
                }
            })
            .map_err(|error| {
                crate::diagnostics::event(LOG, &format!("worker_spawn: {error}"));
            })?;
        let stream = OutputStream {
            stop,
            ask: Box::new(move |request| {
                if request == Request::Stop {
                    // A thread that is gone no longer listens.
                    let _ = stop_sender.send(());
                }
                true
            }),
            worker: Some(worker),
        };
        match receiver.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(stream),
            _ => {
                crate::diagnostics::event(LOG, "open_failed_or_timed_out");
                // Dropping it stops the thread and waits for it.
                Err(())
            }
        }
    }

    fn run(
        mut render: impl FnMut(&mut [f32]) + Send + 'static,
        on_error: impl Fn() + Send + Sync + 'static,
        stop: Arc<AtomicBool>,
        stop_requests: &Receiver<()>,
        ready: &SyncSender<Result<(), ()>>,
    ) -> Result<(), ()> {
        let on_error = Arc::new(on_error);
        let host = cpal::host_from_id(HOST).map_err(|error| {
            crate::diagnostics::event(LOG, &format!("host_open: {error}"));
        })?;
        let default = host.default_output_device().ok_or_else(|| {
            crate::diagnostics::event(LOG, "default_endpoint: not_available");
        })?;
        let endpoint_id = default
            .id()
            .map_err(|error| failure("default_endpoint_id", error))?;
        // CPAL's default-device proxy uses ActivateAudioInterfaceAsync. Resolve
        // the exact selected endpoint so desktop playback uses IMMDevice::Activate.
        // Core Audio's own default output is kept: it moves to headphones that
        // were just connected by itself, a resolved device would stay put.
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let device = default.clone();
        #[cfg(target_os = "windows")]
        let device = host.device_by_id(&endpoint_id).ok_or_else(|| {
            crate::diagnostics::event(LOG, "resolve_selected_endpoint: not_available");
        })?;
        let native = device
            .default_output_config()
            .map_err(|error| failure("mix_format", error))?;
        let channels = native.channels();
        crate::diagnostics::event(
            LOG,
            &format!(
                "selected_endpoint channels={channels} mix_rate_khz={:.3} mix_format={:?} output_rate_khz=48.000 output_format=f32",
                f64::from(native.sample_rate()) / 1000.0,
                native.sample_format()
            ),
        );
        if let Ok(description) = device.description() {
            crate::diagnostics::event(
                LOG,
                &format!(
                    "output_device name={} interface={:?}",
                    description.name(),
                    description.interface_type()
                ),
            );
        }
        let mut mapper = ChannelMapper::new(channels).ok_or_else(|| {
            crate::diagnostics::event(LOG, "channel_mapping: unsupported_channel_count");
        })?;
        let config = cpal::StreamConfig {
            channels,
            sample_rate: SAMPLE_RATE,
            buffer_size: OUTPUT_BUFFER,
        };
        // CPAL 0.18's WASAPI output initializes shared mode with
        // AUTOCONVERTPCM | SRC_DEFAULT_QUALITY. Windows converts this 48 kHz
        // F32 stream to the device's mix rate/format, including Bluetooth.
        // Keep its native channel count; mono is downmixed and surround uses
        // front L/R. No custom resampler or integer conversion is needed.
        let status = Arc::new(Status::default());
        let render_stop = stop.clone();
        let render_status = status.clone();
        let error_stop = stop.clone();
        let error_status = status.clone();
        let callback_error = on_error.clone();
        let stream = device
            .build_output_stream(
                config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    if render_stop.load(Ordering::Acquire) || render_status.failed() {
                        data.fill(0.0);
                    } else {
                        mapper.render(data, &mut render);
                        render_status.started.store(true, Ordering::Release);
                    }
                },
                move |error| {
                    let kind = failure_kind(error.kind());
                    if !error_stop.load(Ordering::Acquire)
                        && kind != 0
                        && error_status.fail(kind, error.message())
                    {
                        callback_error();
                    }
                },
                Some(ACTIVATE_TIMEOUT),
            )
            .map_err(|error| failure("stream_build", error))?;
        if stop.load(Ordering::Acquire) {
            return Err(());
        }
        stream
            .play()
            .map_err(|error| failure("stream_play_request", error))?;
        let start_deadline = Instant::now() + START_TIMEOUT;
        while !status.started.load(Ordering::Acquire) {
            if status.failed() {
                crate::diagnostics::event(
                    LOG,
                    &format!("stream_start_failed {}", status.diagnostic()),
                );
                return Err(());
            }
            if stop.load(Ordering::Acquire) {
                return Err(());
            }
            if Instant::now() >= start_deadline {
                crate::diagnostics::event(LOG, "stream_start_timeout: no_output_callback");
                return Err(());
            }
            thread::sleep(START_INTERVAL);
        }
        if status.failed() {
            crate::diagnostics::event(LOG, &format!("stream_start_failed {}", status.diagnostic()));
            return Err(());
        }
        crate::diagnostics::event(LOG, "stream_started: output_callback_confirmed");
        let _ = ready.try_send(Ok(()));
        // Between checks of the default device the thread sleeps; closing the
        // stream wakes it at once.
        while !status.failed()
            && stop_requests.recv_timeout(ROUTE_CHECK_INTERVAL) == Err(RecvTimeoutError::Timeout)
        {
            if cfg!(target_os = "windows")
                && !status.failed()
                && default.id().ok().as_ref() != Some(&endpoint_id)
            {
                crate::diagnostics::event(LOG, "default_endpoint_changed");
                if status.fail(2, None) {
                    on_error();
                }
            }
        }
        if status.failed() {
            crate::diagnostics::event(
                LOG,
                &format!("stream_runtime_failed {}", status.diagnostic()),
            );
        }
        let _ = stream.pause();
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        cell::{Cell, RefCell},
        io::Cursor,
        rc::Rc,
        sync::mpsc::{self, SyncSender},
        thread,
        time::Duration,
    };

    use pipewire::{self as pw, main_loop::MainLoopRc, properties::properties, spa};

    use super::*;

    const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
    /// The stream's name among PipeWire's nodes.
    pub(super) const NODE_NAME: &str = "vk-fast-player";
    const STRIDE: usize = CHANNELS as usize * std::mem::size_of::<f32>();
    const SCRATCH_SAMPLES: usize = 65_536;

    struct Status {
        ready: RefCell<Option<SyncSender<Result<(), ()>>>>,
        failed: Cell<bool>,
        connected: Cell<bool>,
    }

    impl Status {
        fn ready(&self) {
            if self.failed.get() {
                return;
            }
            self.connected.set(true);
            if let Some(sender) = self.ready.borrow_mut().take() {
                let _ = sender.try_send(Ok(()));
            }
        }

        fn fail(&self, on_error: &dyn Fn()) {
            if !self.failed.replace(true) {
                if let Some(sender) = self.ready.borrow_mut().take() {
                    let _ = sender.try_send(Err(()));
                }
                on_error();
            }
        }
    }

    pub(super) fn open(
        render: impl FnMut(&mut [f32]) + Send + 'static,
        on_error: impl Fn() + Send + 'static,
    ) -> Result<OutputStream, ()> {
        open_at(None, OPEN_TIMEOUT, render, on_error)
    }

    /// Opens the stream on the PipeWire server `remote`, the user's own by
    /// default, or fails within `timeout`.
    fn open_at(
        remote: Option<String>,
        timeout: Duration,
        render: impl FnMut(&mut [f32]) + Send + 'static,
        on_error: impl Fn() + Send + 'static,
    ) -> Result<OutputStream, ()> {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let (request_sender, requests) = pw::channel::channel();
        let worker = thread::Builder::new()
            .name("vk-pipewire".into())
            .spawn(move || {
                let on_error: Rc<dyn Fn()> = Rc::new(on_error);
                let status = Rc::new(Status {
                    ready: RefCell::new(Some(sender)),
                    failed: Cell::new(false),
                    connected: Cell::new(false),
                });
                if run(
                    remote.as_deref(),
                    // The thread gives up a little before its owner does.
                    timeout.mul_f32(0.98),
                    render,
                    on_error.clone(),
                    status.clone(),
                    worker_stop.clone(),
                    requests,
                )
                .is_err()
                    && !worker_stop.load(Ordering::Acquire)
                {
                    status.fail(on_error.as_ref());
                }
            })
            .map_err(|_| ())?;
        let stream = OutputStream {
            stop,
            ask: Box::new(move |request| request_sender.send(request).is_ok()),
            worker: Some(worker),
        };
        match receiver.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(stream),
            // Dropping the stream stops its thread and waits for it.
            _ => Err(()),
        }
    }

    /// Has `mainloop` follow the owner's requests while it runs. One made
    /// before that waits in the channel, so none is ever missed.
    fn follow_requests(
        mainloop: &MainLoopRc,
        requests: pw::channel::Receiver<Request>,
        set_active: impl Fn(bool) + 'static,
    ) -> pw::channel::AttachedReceiver<'_, Request> {
        let quit_loop = mainloop.clone();
        requests.attach(mainloop.loop_(), move |request| match request {
            Request::Stop => quit_loop.quit(),
            Request::Active(active) => set_active(active),
        })
    }

    fn run(
        remote: Option<&str>,
        connect_within: Duration,
        mut render: impl FnMut(&mut [f32]) + Send + 'static,
        on_error: Rc<dyn Fn()>,
        status: Rc<Status>,
        stop: Arc<AtomicBool>,
        requests: pw::channel::Receiver<Request>,
    ) -> Result<(), ()> {
        let mainloop = MainLoopRc::new(None).map_err(|_| ())?;
        let mut client = properties! {
            *pw::keys::APP_NAME => "VK Fast",
            *pw::keys::APP_ID => "vk-fast",
        };
        if let Some(remote) = remote {
            client.insert(*pw::keys::REMOTE_NAME, remote);
        }
        let context = pw::context::ContextRc::new(&mainloop, Some(client)).map_err(|_| ())?;
        let core = context.connect_rc(None).map_err(|_| ())?;

        let errors_loop = mainloop.clone();
        let errors_status = status.clone();
        let errors_callback = on_error.clone();
        let errors_stop = stop.clone();
        let _core_listener = core
            .add_listener_local()
            .error(move |_, _, _, _| {
                if !errors_stop.load(Ordering::Acquire) {
                    errors_status.fail(errors_callback.as_ref());
                }
                errors_loop.quit();
            })
            .register();

        let stream = pw::stream::StreamRc::new(
            core.clone(),
            NODE_NAME,
            properties! {
                *pw::keys::APP_NAME => "VK Fast",
                *pw::keys::NODE_NAME => NODE_NAME,
                *pw::keys::NODE_DESCRIPTION => "VK Fast",
                *pw::keys::MEDIA_NAME => "VK Fast music",
                *pw::keys::MEDIA_TYPE => "Audio",
                *pw::keys::MEDIA_CATEGORY => "Playback",
                *pw::keys::MEDIA_ROLE => "Music",
                *pw::keys::AUDIO_CHANNELS => "2",
                *pw::keys::AUDIO_RATE => "48000",
                *pw::keys::NODE_LATENCY => "1024/48000",
            },
        )
        .map_err(|_| ())?;

        let state_loop = mainloop.clone();
        let state_status = status.clone();
        let state_error = on_error.clone();
        let state_stop = stop.clone();
        let format_loop = mainloop.clone();
        let format_status = status.clone();
        let format_error = on_error.clone();
        let process_stop = stop.clone();
        // Allocate once on the owner thread. The process callback performs no
        // allocation, float-to-byte cast, blocking I/O, or mutex acquisition.
        let mut scratch = vec![0.0_f32; SCRATCH_SAMPLES];
        let _stream_listener = stream
            .add_local_listener::<()>()
            .state_changed(move |_, _, _, new| match new {
                // Paused is also where `set_active(false)` leaves the stream:
                // it is connected, not lost.
                pw::stream::StreamState::Paused | pw::stream::StreamState::Streaming => {
                    state_status.ready()
                }
                pw::stream::StreamState::Error(_) => {
                    if !state_stop.load(Ordering::Acquire) {
                        state_status.fail(state_error.as_ref());
                    }
                    state_loop.quit();
                }
                pw::stream::StreamState::Unconnected if state_status.connected.get() => {
                    if !state_stop.load(Ordering::Acquire) {
                        state_status.fail(state_error.as_ref());
                    }
                    state_loop.quit();
                }
                _ => (),
            })
            .param_changed(move |_, _, id, param| {
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                let Some(param) = param else {
                    return;
                };
                let mut info = spa::param::audio::AudioInfoRaw::new();
                if info.parse(param).is_err()
                    || info.format() != spa::param::audio::AudioFormat::F32LE
                    || info.rate() != SAMPLE_RATE
                    || info.channels() != u32::from(CHANNELS)
                {
                    format_status.fail(format_error.as_ref());
                    format_loop.quit();
                }
            })
            .process(move |stream, _| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let requested = usize::try_from(buffer.requested()).unwrap_or(usize::MAX);
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let frames = if let Some(bytes) = data.data() {
                    let frames = frame_count(bytes.len(), requested, scratch.len());
                    let samples = &mut scratch[..frames * usize::from(CHANNELS)];
                    samples.fill(0.0);
                    if !process_stop.load(Ordering::Acquire) {
                        render(samples);
                    }
                    write_samples(&mut bytes[..frames * STRIDE], samples);
                    frames
                } else {
                    0
                };
                let chunk = data.chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = STRIDE as i32;
                *chunk.size_mut() = (frames * STRIDE) as u32;
            })
            .register()
            .map_err(|_| ())?;

        let mut info = spa::param::audio::AudioInfoRaw::new();
        info.set_format(spa::param::audio::AudioFormat::F32LE);
        info.set_rate(SAMPLE_RATE);
        info.set_channels(u32::from(CHANNELS));
        let mut positions = [0; spa::param::audio::MAX_CHANNELS];
        positions[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        positions[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(positions);
        let format = spa::pod::Value::Object(spa::pod::Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Format,
            id: spa::sys::SPA_PARAM_EnumFormat,
            properties: info.into(),
        });
        let encoded =
            spa::pod::serialize::PodSerializer::serialize(Cursor::new(Vec::new()), &format)
                .map_err(|_| ())?
                .0
                .into_inner();
        let format = spa::pod::Pod::from_bytes(&encoded).ok_or(())?;
        stream
            .connect(
                spa::utils::Direction::Output,
                None,
                pw::stream::StreamFlags::AUTOCONNECT
                    | pw::stream::StreamFlags::MAP_BUFFERS
                    | pw::stream::StreamFlags::RT_PROCESS,
                &mut [format],
            )
            .map_err(|_| ())?;

        // Goes off once, for a server that never answers.
        let timer_loop = mainloop.clone();
        let timer_status = status.clone();
        let timer_error = on_error.clone();
        let timer = mainloop.loop_().add_timer(move |_| {
            if !timer_status.connected.get() {
                timer_status.fail(timer_error.as_ref());
                timer_loop.quit();
            }
        });
        timer
            .update_timer(Some(connect_within), None)
            .into_result()
            .map_err(|_| ())?;
        let active_loop = mainloop.clone();
        let active_stream = stream.clone();
        let _requests = follow_requests(&mainloop, requests, move |active| {
            // A stream that cannot run again is as good as a lost device.
            if active_stream.set_active(active).is_err() && active {
                if !stop.load(Ordering::Acquire) {
                    status.fail(on_error.as_ref());
                }
                active_loop.quit();
            }
        });
        mainloop.run();
        let _ = stream.disconnect();
        Ok(())
    }

    fn frame_count(bytes: usize, requested: usize, scratch_samples: usize) -> usize {
        let available = (bytes / STRIDE).min(scratch_samples / usize::from(CHANNELS));
        if requested == 0 {
            available
        } else {
            available.min(requested)
        }
    }

    fn write_samples(bytes: &mut [u8], samples: &[f32]) {
        for (target, sample) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
            *target = sample.to_le_bytes();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Runs `work` on its own thread and fails the test if it hangs.
        fn finishes<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
            let (sender, receiver) = mpsc::channel();
            thread::spawn(move || sender.send(work()));
            receiver
                .recv_timeout(Duration::from_secs(30))
                .expect("The audio thread hangs")
        }

        #[test]
        fn a_stop_asked_before_the_loop_runs_still_ends_it() {
            finishes(|| {
                let mainloop = MainLoopRc::new(None).unwrap();
                let (sender, requests) = pw::channel::channel();
                assert!(sender.send(Request::Stop).is_ok());
                let _requests = follow_requests(&mainloop, requests, |_| {});
                mainloop.run();
            });
        }

        #[test]
        fn the_loop_sleeps_until_asked_and_follows_requests_in_order() {
            let (sender, requests) = pw::channel::channel();
            let (seen, active) = mpsc::channel();
            let worker = thread::spawn(move || {
                let mainloop = MainLoopRc::new(None).unwrap();
                let _requests = follow_requests(&mainloop, requests, move |active| {
                    let _ = seen.send(active);
                });
                mainloop.run();
            });
            let next = || active.recv_timeout(Duration::from_secs(30)).unwrap();
            for wanted in [false, true, false] {
                assert!(sender.send(Request::Active(wanted)).is_ok());
                assert_eq!(next(), wanted);
            }
            let stream = OutputStream {
                stop: Arc::default(),
                ask: Box::new(move |request| sender.send(request).is_ok()),
                worker: Some(worker),
            };
            finishes(move || drop(stream));
        }

        #[test]
        fn a_server_that_never_answers_fails_the_open_and_closing_it_does_not_hang() {
            let mut suffix = [0_u8; 8];
            getrandom::fill(&mut suffix).unwrap();
            let name = format!("vk-fast-pipewire-{}", u64::from_le_bytes(suffix));
            let socket = std::env::temp_dir().join(name);
            let server = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let remote = socket.to_str().unwrap().to_owned();
            let opened = finishes(move || {
                open_at(Some(remote), Duration::from_millis(500), |_| {}, || {}).is_ok()
            });
            assert!(!opened);
            drop(server);
            std::fs::remove_file(&socket).unwrap();
        }

        #[test]
        fn native_buffers_respect_quantum_channels_and_scratch_capacity() {
            assert_eq!(frame_count(8192, 128, 2048), 128);
            assert_eq!(frame_count(8192, 0, 2048), 1024);
            assert_eq!(frame_count(8192, 2048, 256), 128);
            assert_eq!(frame_count(7, 128, 2048), 0);
            let mut bytes = [0; 8];
            write_samples(&mut bytes, &[0.25, -0.5]);
            assert_eq!(f32::from_le_bytes(bytes[..4].try_into().unwrap()), 0.25);
            assert_eq!(f32::from_le_bytes(bytes[4..].try_into().unwrap()), -0.5);
        }
    }
}
