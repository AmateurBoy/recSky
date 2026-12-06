//! libpulse implementation: one standard mainloop per thread, driven by hand with a 100 ms poll
//! timeout so that a stop request is seen promptly. All libpulse objects stay on that thread.

use crate::{AppStream, AudioSystem, CaptureError, CaptureEvent, Device, Source, Spec};
use libpulse_binding as pa;
use pa::callbacks::ListResult;
use pa::context::subscribe::{Facility, InterestMaskSet, Operation as SubOp};
use pa::context::{Context, FlagSet as CtxFlags, State as CtxState};
use pa::def::BufferAttr;
use pa::mainloop::standard::{IterateResult, Mainloop};
use pa::operation::{Operation, State as OpState};
use pa::proplist::{properties, Proplist};
use pa::sample::{Format, Spec as PaSpec};
use pa::stream::{FlagSet as StreamFlags, PeekResult, State as StreamState, Stream};
use pa::time::MicroSeconds;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const APP_NAME: &str = "recSky";
/// How much audio the server hands over at once.
const FRAGMENT: Duration = Duration::from_millis(50);
const RECONNECT_MAX_BACKOFF: Duration = Duration::from_secs(2);

/// A context on its own mainloop. Field order matters: the context is dropped before its loop.
struct Conn {
    ctx: Context,
    ml: Mainloop,
}

impl Conn {
    /// Connects and waits until the context is ready. With `dirty`, subscribes to server, sink
    /// and source changes and sets the flag on each.
    fn open(name: &str, dirty: Option<Rc<Cell<bool>>>) -> Result<Conn, CaptureError> {
        let err = |m: &str| CaptureError::Connect(m.to_string());
        let ml = Mainloop::new().ok_or_else(|| err("cannot create a mainloop"))?;
        let mut props = Proplist::new().ok_or_else(|| err("cannot create a property list"))?;
        let _ = props.set_str(properties::APPLICATION_NAME, APP_NAME);
        let _ = props.set_str(properties::APPLICATION_ID, "recsky");
        let ctx = Context::new_with_proplist(&ml, name, &props)
            .ok_or_else(|| err("cannot create a context"))?;
        let mut conn = Conn { ctx, ml };
        conn.ctx
            .connect(None, CtxFlags::NOAUTOSPAWN, None)
            .map_err(|e| CaptureError::Connect(format!("{e}")))?;
        loop {
            conn.iterate()?;
            match conn.ctx.get_state() {
                CtxState::Ready => break,
                CtxState::Failed | CtxState::Terminated => {
                    return Err(CaptureError::Connect(format!("{}", conn.ctx.errno())))
                }
                _ => {}
            }
        }
        if let Some(flag) = dirty {
            conn.ctx
                .set_subscribe_callback(Some(Box::new(move |fac, op, _| match (fac, op) {
                    (Some(Facility::Server), _) => flag.set(true),
                    (
                        Some(Facility::Sink | Facility::Source),
                        Some(SubOp::New | SubOp::Removed),
                    ) => flag.set(true),
                    _ => {}
                })));
            let op = conn.ctx.subscribe(
                InterestMaskSet::SERVER | InterestMaskSet::SINK | InterestMaskSet::SOURCE,
                |_| {},
            );
            conn.wait(op)?;
        }
        Ok(conn)
    }

    fn iterate(&mut self) -> Result<(), CaptureError> {
        match self.ml.iterate(true) {
            IterateResult::Success(_) => Ok(()),
            IterateResult::Quit(_) => Err(CaptureError::Other("the mainloop quit".into())),
            IterateResult::Err(e) => Err(CaptureError::Other(format!("mainloop: {e}"))),
        }
    }

    /// One pass of the loop that returns after at most `timeout`.
    fn pump(&mut self, timeout: Duration) -> Result<(), CaptureError> {
        let t = MicroSeconds(timeout.as_micros() as u64);
        let fail = |e: pa::error::PAErr| CaptureError::Other(format!("mainloop: {e}"));
        self.ml.prepare(Some(t)).map_err(fail)?;
        self.ml.poll().map_err(fail)?;
        self.ml.dispatch().map_err(fail)?;
        Ok(())
    }

    fn wait<T: ?Sized>(&mut self, op: Operation<T>) -> Result<(), CaptureError> {
        while op.get_state() == OpState::Running {
            self.iterate()?;
        }
        Ok(())
    }

    fn server(&mut self) -> Result<ServerSnapshot, CaptureError> {
        let out = Rc::new(RefCell::new(None));
        let o = Rc::clone(&out);
        let op = self.ctx.introspect().get_server_info(move |i| {
            *o.borrow_mut() = Some(ServerSnapshot {
                name: i.server_name.as_deref().unwrap_or_default().to_string(),
                version: i.server_version.as_deref().unwrap_or_default().to_string(),
                default_sink: i.default_sink_name.as_deref().map(str::to_string),
                default_source: i.default_source_name.as_deref().map(str::to_string),
            });
        });
        self.wait(op)?;
        let snapshot = out.borrow_mut().take();
        snapshot.ok_or_else(|| CaptureError::Other("no server info".into()))
    }

    fn sinks(&mut self) -> Result<Vec<Device>, CaptureError> {
        let out = Rc::new(RefCell::new(Vec::new()));
        let o = Rc::clone(&out);
        let op = self.ctx.introspect().get_sink_info_list(move |r| {
            if let ListResult::Item(i) = r {
                o.borrow_mut().push(Device {
                    index: i.index,
                    name: i.name.as_deref().unwrap_or_default().to_string(),
                    description: i.description.as_deref().unwrap_or_default().to_string(),
                    rate: i.sample_spec.rate,
                    channels: i.sample_spec.channels,
                    monitor: i.monitor_source_name.as_deref().map(str::to_string),
                });
            }
        });
        self.wait(op)?;
        let list = std::mem::take(&mut *out.borrow_mut());
        Ok(list)
    }

    /// All sources, monitors included, with the sink each one monitors.
    fn sources(&mut self) -> Result<Vec<(Device, Option<u32>)>, CaptureError> {
        let out = Rc::new(RefCell::new(Vec::new()));
        let o = Rc::clone(&out);
        let op = self.ctx.introspect().get_source_info_list(move |r| {
            if let ListResult::Item(i) = r {
                o.borrow_mut().push((
                    Device {
                        index: i.index,
                        name: i.name.as_deref().unwrap_or_default().to_string(),
                        description: i.description.as_deref().unwrap_or_default().to_string(),
                        rate: i.sample_spec.rate,
                        channels: i.sample_spec.channels,
                        monitor: None,
                    },
                    i.monitor_of_sink,
                ));
            }
        });
        self.wait(op)?;
        let list = std::mem::take(&mut *out.borrow_mut());
        Ok(list)
    }

    fn apps(&mut self) -> Result<Vec<AppStream>, CaptureError> {
        let out = Rc::new(RefCell::new(Vec::new()));
        let o = Rc::clone(&out);
        let op = self.ctx.introspect().get_sink_input_info_list(move |r| {
            if let ListResult::Item(i) = r {
                o.borrow_mut().push(AppStream {
                    index: i.index,
                    sink: i.sink,
                    app_name: i.proplist.get_str(properties::APPLICATION_NAME),
                    binary: i.proplist.get_str(properties::APPLICATION_PROCESS_BINARY),
                    media_name: i.proplist.get_str(properties::MEDIA_NAME),
                    corked: i.corked,
                });
            }
        });
        self.wait(op)?;
        let list = std::mem::take(&mut *out.borrow_mut());
        Ok(list)
    }

    fn move_source_output(&mut self, output: u32, source: u32) -> Result<bool, CaptureError> {
        let ok = Rc::new(Cell::new(false));
        let o = Rc::clone(&ok);
        let op = self.ctx.introspect().move_source_output_by_index(
            output,
            source,
            Some(Box::new(move |success| o.set(success))),
        );
        self.wait(op)?;
        Ok(ok.get())
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.ctx.disconnect();
    }
}

struct ServerSnapshot {
    name: String,
    version: String,
    default_sink: Option<String>,
    default_source: Option<String>,
}

/// Lists the server, devices and application streams.
pub fn probe() -> Result<AudioSystem, CaptureError> {
    let mut c = Conn::open(&format!("{APP_NAME} probe"), None)?;
    let server = c.server()?;
    let sinks = c.sinks()?;
    let sources = c.sources()?;
    let apps = c.apps()?;
    Ok(AudioSystem {
        server_name: server.name,
        server_version: server.version,
        default_sink: server.default_sink,
        default_source: server.default_source,
        sinks,
        sources: sources
            .into_iter()
            .filter(|(_, m)| m.is_none())
            .map(|(d, _)| d)
            .collect(),
        apps,
    })
}

/// The device a source should record from right now: `(source index, source name)`.
/// `None` for an application stream, which the server routes itself.
fn desired_device(c: &mut Conn, source: &Source) -> Result<Option<(u32, String)>, CaptureError> {
    match source {
        Source::App { .. } => Ok(None),
        Source::SystemMonitor { sink } => {
            let sinks = c.sinks()?;
            let chosen = match sink
                .as_deref()
                .and_then(|n| sinks.iter().find(|s| s.name == n))
            {
                Some(s) => s,
                None => {
                    let default = c.server()?.default_sink;
                    let name = default.as_deref().unwrap_or_default();
                    sinks
                        .iter()
                        .find(|s| s.name == name)
                        .or_else(|| sinks.first())
                        .ok_or_else(|| CaptureError::Stream("there is no output device".into()))?
                }
            };
            let monitor = chosen.monitor.clone().ok_or_else(|| {
                CaptureError::Stream(format!("output {} has no monitor", chosen.name))
            })?;
            let sources = c.sources()?;
            let (dev, _) = sources
                .into_iter()
                .find(|(d, _)| d.name == monitor)
                .ok_or_else(|| CaptureError::Stream(format!("monitor {monitor} not found")))?;
            Ok(Some((dev.index, dev.name)))
        }
        Source::Input { source } => {
            let sources = c.sources()?;
            let explicit = source
                .as_deref()
                .and_then(|n| sources.iter().find(|(d, _)| d.name == n));
            let found = match explicit {
                Some((d, _)) => Some(d.clone()),
                None => {
                    let default = c.server()?.default_source;
                    let name = default.as_deref().unwrap_or_default();
                    sources
                        .iter()
                        .find(|(d, _)| d.name == name)
                        .or_else(|| sources.iter().find(|(_, m)| m.is_none()))
                        .map(|(d, _)| d.clone())
                }
            };
            let d = found.ok_or_else(|| CaptureError::Stream("there is no input device".into()))?;
            Ok(Some((d.index, d.name)))
        }
    }
}

struct Open {
    stream: Stream,
    device: String,
}

fn open_stream(
    c: &mut Conn,
    source: &Source,
    spec: Spec,
    label: &str,
    moved: &Rc<Cell<bool>>,
    tx: &Sender<CaptureEvent>,
) -> Result<Open, CaptureError> {
    let serr = |m: String| CaptureError::Stream(m);
    let pa_spec = PaSpec {
        format: Format::S16le,
        rate: spec.rate,
        channels: spec.channels,
    };
    if !pa_spec.is_valid() {
        return Err(serr(format!("invalid sample spec {spec:?}")));
    }
    let target = desired_device(c, source)?;
    let mut props = Proplist::new().ok_or_else(|| serr("cannot create a property list".into()))?;
    let _ = props.set_str(properties::MEDIA_NAME, label);
    let mut stream = Stream::new_with_proplist(&mut c.ctx, label, &pa_spec, None, &mut props)
        .ok_or_else(|| serr(format!("{}", c.ctx.errno())))?;
    if let Source::App { sink_input } = source {
        stream
            .set_monitor_stream(*sink_input)
            .map_err(|e| serr(format!("{e}")))?;
    }
    let m = Rc::clone(moved);
    stream.set_moved_callback(Some(Box::new(move || m.set(true))));
    let t = tx.clone();
    stream.set_overflow_callback(Some(Box::new(move || {
        let _ = t.send(CaptureEvent::Overflow);
    })));
    let fragsize =
        (spec.rate as u128 * spec.frame_bytes() as u128 * FRAGMENT.as_millis() / 1000) as u32;
    let attr = BufferAttr {
        maxlength: u32::MAX,
        tlength: u32::MAX,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize,
    };
    // No DONT_INHIBIT_AUTO_SUSPEND: an open monitor keeps its sink awake, so silence is still
    // delivered as samples and the track keeps real time.
    stream
        .connect_record(
            target.as_ref().map(|(_, n)| n.as_str()),
            Some(&attr),
            StreamFlags::ADJUST_LATENCY,
        )
        .map_err(|e| serr(format!("{e}")))?;
    loop {
        match stream.get_state() {
            StreamState::Ready => break,
            StreamState::Failed | StreamState::Terminated => {
                return Err(serr(format!("{}", c.ctx.errno())));
            }
            _ => c.iterate()?,
        }
    }
    if std::env::var_os("RECSKY_DEBUG").is_some() {
        eprintln!(
            "[recsky] {label}: requested {attr:?}, got {:?}",
            stream.get_buffer_attr()
        );
    }
    moved.set(false);
    let device = stream
        .get_device_name()
        .map(|n| n.to_string())
        .unwrap_or_default();
    Ok(Open { stream, device })
}

/// Moves every whole frame the server has for us into `tx`.
fn drain(stream: &mut Stream, spec: Spec, pending: &mut Vec<u8>, tx: &Sender<CaptureEvent>) {
    let fb = spec.frame_bytes();
    loop {
        match stream.peek() {
            Ok(PeekResult::Empty) | Err(_) => break,
            Ok(PeekResult::Hole(bytes)) => {
                let _ = tx.send(CaptureEvent::Hole { bytes });
                let _ = stream.discard();
            }
            Ok(PeekResult::Data(d)) => {
                pending.extend_from_slice(d);
                let _ = stream.discard();
            }
        }
    }
    let whole = pending.len() / fb * fb;
    if whole > 0 {
        let samples: Vec<i16> = pending[..whole]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        pending.drain(..whole);
        let _ = tx.send(CaptureEvent::Data {
            samples,
            at: Instant::now(),
        });
    }
}

/// Re-points the stream at the device it should record from; returns the new device, if any.
fn reroute(c: &mut Conn, open: &mut Open, source: &Source) -> Result<Option<String>, CaptureError> {
    let current = open
        .stream
        .get_device_name()
        .map(|n| n.to_string())
        .unwrap_or_default();
    let mut changed = (current != open.device).then(|| current.clone());
    if let (Some((idx, name)), Some(output)) = (desired_device(c, source)?, open.stream.get_index())
    {
        if name != current && c.move_source_output(output, idx)? {
            changed = Some(name);
        }
    }
    if let Some(dev) = &changed {
        open.device = dev.clone();
    }
    Ok(changed)
}

fn sleep_unless_stopped(d: Duration, stop: &AtomicBool) {
    let until = Instant::now() + d;
    while Instant::now() < until && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn run_capture(
    source: Source,
    spec: Spec,
    label: &str,
    stop: Arc<AtomicBool>,
    tx: Sender<CaptureEvent>,
    ready: SyncSender<Result<String, CaptureError>>,
) {
    let name = format!("{APP_NAME} {label}");
    let dirty = Rc::new(Cell::new(false));
    let moved = Rc::new(Cell::new(false));
    let first = Conn::open(&name, Some(Rc::clone(&dirty)))
        .and_then(|mut c| open_stream(&mut c, &source, spec, label, &moved, &tx).map(|o| (c, o)));
    let (mut conn, open) = match first {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(open.device.clone()));
    let mut open = Some(open);
    let mut pending = Vec::new();

    'run: loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let pumped = conn.pump(Duration::from_millis(100));
        let mut lost: Option<String> = pumped.err().map(|e| format!("{e}"));
        if lost.is_none() && !conn.ctx.get_state().is_good() {
            lost = Some("connection to the sound server lost".into());
        }
        if lost.is_none() {
            if let Some(o) = open.as_mut() {
                match o.stream.get_state() {
                    StreamState::Ready => drain(&mut o.stream, spec, &mut pending, &tx),
                    StreamState::Failed | StreamState::Terminated => {
                        lost = Some(match &source {
                            Source::App { .. } => "the application closed its stream".into(),
                            _ => "the sound server closed the stream".into(),
                        });
                    }
                    _ => {}
                }
            }
        }
        if lost.is_none() && (dirty.replace(false) | moved.replace(false)) {
            if let Some(o) = open.as_mut() {
                match reroute(&mut conn, o, &source) {
                    Ok(Some(device)) => {
                        let reason = "the default device changed or the device went away".into();
                        let _ = tx.send(CaptureEvent::Moved { device, reason });
                    }
                    Ok(None) => {}
                    Err(e) => lost = Some(format!("{e}")),
                }
            }
        }
        let Some(reason) = lost else { continue };

        if let Some(mut o) = open.take() {
            let _ = o.stream.disconnect();
        }
        pending.clear();
        if matches!(source, Source::App { .. }) {
            let _ = tx.send(CaptureEvent::Ended { reason });
            return;
        }
        let lost_at = Instant::now();
        let mut backoff = Duration::from_millis(250);
        loop {
            sleep_unless_stopped(backoff, &stop);
            if stop.load(Ordering::SeqCst) {
                break 'run;
            }
            backoff = (backoff * 2).min(RECONNECT_MAX_BACKOFF);
            if !conn.ctx.get_state().is_good() {
                match Conn::open(&name, Some(Rc::clone(&dirty))) {
                    Ok(c) => conn = c,
                    Err(_) => continue,
                }
            }
            if let Ok(o) = open_stream(&mut conn, &source, spec, label, &moved, &tx) {
                let device = o.device.clone();
                open = Some(o);
                let _ = tx.send(CaptureEvent::Reconnected {
                    device,
                    lost_at,
                    reason,
                });
                break;
            }
        }
    }

    if let Some(mut o) = open.take() {
        if o.stream.get_state() == StreamState::Ready {
            drain(&mut o.stream, spec, &mut pending, &tx);
        }
        let _ = o.stream.disconnect();
    }
}
