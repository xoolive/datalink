//! A datalink receiver owning an SDR: VHF ACARS and VDL Mode 2 channels
//! decoded on a thread of its own, the events coming back as the JSON lines
//! the `datalink` CLI writes, through a listener the application implements.

use std::str::FromStr;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use datalink::receiver::{self, DatalinkReceiver as Decoder, Region, Service};
use desperado::dsp::spectrum::SpectrumTap;
use desperado::{DeviceConfig, Gain, GainElement, GainElementName, IqAsyncSource};
use futures::StreamExt;

/// A datalink service carried on VHF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum DatalinkService {
    /// Classic ACARS (131 MHz band).
    Acars,
    /// VDL Mode 2 (136 MHz band).
    Vdl2,
}

impl From<DatalinkService> for Service {
    fn from(service: DatalinkService) -> Self {
        match service {
            DatalinkService::Acars => Self::Acars,
            DatalinkService::Vdl2 => Self::Vdl2,
        }
    }
}

impl From<Service> for DatalinkService {
    fn from(service: Service) -> Self {
        match service {
            Service::Acars => Self::Acars,
            Service::Vdl2 => Self::Vdl2,
        }
    }
}

/// One channel of a service.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct DatalinkChannel {
    pub service: DatalinkService,
    pub frequency_hz: u32,
}

/// Where to centre a device to take a region's channels.
#[derive(Debug, Clone, uniffi::Record)]
pub struct DatalinkPlan {
    pub center_hz: u32,
    /// The channels within the band, most used first.
    pub channels: Vec<DatalinkChannel>,
    /// The region's channels the band cannot take.
    pub left_out: Vec<DatalinkChannel>,
}

fn channels(list: &[(Service, u32)]) -> Vec<DatalinkChannel> {
    list.iter()
        .map(|&(service, frequency_hz)| DatalinkChannel {
            service: service.into(),
            frequency_hz,
        })
        .collect()
}

/// Where a receiver is: each region uses its own channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DatalinkRegion {
    Europe,
    /// The United States and Canada.
    NorthAmerica,
    /// Every channel known anywhere.
    World,
}

impl From<DatalinkRegion> for Region {
    fn from(region: DatalinkRegion) -> Self {
        match region {
            DatalinkRegion::Europe => Self::Europe,
            DatalinkRegion::NorthAmerica => Self::NorthAmerica,
            DatalinkRegion::World => Self::World,
        }
    }
}

/// The region of a country (ISO 3166 code).
#[uniffi::export]
pub fn datalink_region(country: String) -> DatalinkRegion {
    match Region::of_country(&country) {
        Region::Europe => DatalinkRegion::Europe,
        Region::NorthAmerica => DatalinkRegion::NorthAmerica,
        Region::World => DatalinkRegion::World,
    }
}

/// A service's channels in a region (Hz), most used first.
#[uniffi::export]
pub fn datalink_channels(service: DatalinkService, region: DatalinkRegion) -> Vec<u32> {
    Service::from(service).channels(region.into()).to_vec()
}

/// The lowest sample rate taking all these channels.
#[uniffi::export]
pub fn datalink_required_rate(channels: Vec<DatalinkChannel>) -> u32 {
    let frequencies: Vec<u32> = channels.iter().map(|c| c.frequency_hz).collect();
    receiver::required_rate(&frequencies)
}

/// Where to centre a device sampling at `sample_rate` for these channels
/// (the first preferred when they do not all fit).
#[uniffi::export]
pub fn datalink_plan_channels(channels: Vec<DatalinkChannel>, sample_rate: u32) -> DatalinkPlan {
    let wanted = channels
        .iter()
        .map(|c| (Service::from(c.service), c.frequency_hz))
        .collect();
    let plan = receiver::plan_channels(wanted, sample_rate);
    DatalinkPlan {
        center_hz: plan.center_hz,
        channels: self::channels(&plan.channels),
        left_out: self::channels(&plan.left_out),
    }
}

/// Where to centre a device sampling at `sample_rate` to take the channels
/// of `services` used around `country` (ISO 3166 code; every known channel
/// when unknown).
#[uniffi::export]
pub fn datalink_plan(
    services: Vec<DatalinkService>,
    country: Option<String>,
    sample_rate: u32,
) -> DatalinkPlan {
    let region = country.as_deref().map_or(Region::World, Region::of_country);
    let services: Vec<Service> = services.into_iter().map(Service::from).collect();
    let plan = receiver::plan(&services, region, sample_rate);
    DatalinkPlan {
        center_hz: plan.center_hz,
        channels: channels(&plan.channels),
        left_out: channels(&plan.left_out),
    }
}

/// Tuner gain.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum DatalinkGain {
    /// The device's automatic gain.
    Auto,
    /// One value, dB (RTL-SDR tuner gain; Airspy's overall gain).
    Manual { db: f64 },
    /// Airspy's stages, dB: LNA, mixer, VGA.
    Stages { lna: f64, mixer: f64, vga: f64 },
}

impl From<DatalinkGain> for Gain {
    fn from(gain: DatalinkGain) -> Self {
        let element = |name, value_db| GainElement { name, value_db };
        match gain {
            DatalinkGain::Auto => Self::Auto,
            DatalinkGain::Manual { db } => Self::Manual(db),
            DatalinkGain::Stages { lna, mixer, vga } => Self::Elements(vec![
                element(GainElementName::Lna, lna),
                element(GainElementName::Mix, mixer),
                element(GainElementName::Vga, vga),
            ]),
        }
    }
}

/// What a receiver has decoded so far.
#[derive(Debug, Clone, uniffi::Record)]
pub struct DatalinkCounts {
    /// Frames out of the demodulators.
    pub frames: u64,
    /// Frames that made sense (ACARS parsed, VDL2 checksum right).
    pub messages: u64,
}

/// What a receiver reports, from its own thread.
#[uniffi::export(with_foreign)]
pub trait DatalinkListener: Send + Sync {
    /// One decoded message, the JSON line `datalink` writes.
    fn on_message(&self, json: String);
    /// Something failed; the receiver goes on when it can.
    fn on_error(&self, message: String);
    /// A line of the captured band's spectrum (power, dB), while asked for.
    fn on_spectrum(&self, center_mhz: f64, sample_rate: u32, power_db: Vec<f32>);
    /// The device was lost, or the receiver stopped.
    fn on_stopped(&self);
}

/// Why a receiver call failed.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum DatalinkReceiverError {
    /// The device could not be opened (busy, unplugged, unknown URI…).
    #[error("{0}")]
    Source(String),
    /// Refused: a channel outside the band, no channel…
    #[error("{0}")]
    Refused(String),
    #[error("the receiver has stopped")]
    Stopped,
}

/// The device: `rtlsdr://?serial=…` or `airspy://…`, with its gain
/// settings; the receiver adds the frequency and the rate.
#[derive(Debug, Clone, uniffi::Record)]
pub struct DatalinkSettings {
    pub device: String,
    pub sample_rate: u32,
    pub center_hz: u32,
    pub channels: Vec<DatalinkChannel>,
    /// Names the source in the events' metadata.
    pub name: String,
}

enum Command {
    Gain(Gain, Sender<Result<(), String>>),
    Spectrum(Option<(usize, f64)>),
    Stop,
}

/// Decodes datalink channels from a device, on a thread of its own.
#[derive(uniffi::Object)]
pub struct DatalinkReceiver {
    commands: Mutex<Option<Sender<Command>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    counts: Arc<Mutex<DatalinkCounts>>,
}

/// The device URI with the receiver's tuning, any given before replaced.
fn tuned(uri: &str, center_hz: u32, sample_rate: u32) -> String {
    let (base, query) = uri.split_once('?').unwrap_or((uri, ""));
    let mut params = vec![format!("freq={center_hz}"), format!("rate={sample_rate}")];
    params.extend(
        query
            .split('&')
            .filter(|p| {
                let key = p.split('=').next().unwrap_or("");
                !p.is_empty() && !matches!(key, "freq" | "frequency" | "rate" | "sample_rate")
            })
            .map(String::from),
    );
    format!("{base}?{}", params.join("&"))
}

#[uniffi::export]
impl DatalinkReceiver {
    /// Opens the device and starts decoding the channels.
    #[uniffi::constructor]
    pub fn start(
        settings: DatalinkSettings,
        listener: Arc<dyn DatalinkListener>,
    ) -> Result<Arc<Self>, DatalinkReceiverError> {
        if settings.channels.is_empty() {
            return Err(DatalinkReceiverError::Refused(
                "no channel to decode".into(),
            ));
        }
        let list: Vec<(Service, u32)> = settings
            .channels
            .iter()
            .map(|c| (c.service.into(), c.frequency_hz))
            .collect();
        let decoder = Decoder::new(
            settings.sample_rate,
            settings.center_hz,
            &list,
            &settings.name,
        )
        .map_err(DatalinkReceiverError::Refused)?;
        let uri = tuned(&settings.device, settings.center_hz, settings.sample_rate);
        let device = DeviceConfig::from_str(&uri)
            .map_err(|e| DatalinkReceiverError::Source(e.to_string()))?;
        let counts = Arc::new(Mutex::new(DatalinkCounts {
            frames: 0,
            messages: 0,
        }));
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = Worker {
            decoder,
            listener,
            counts: counts.clone(),
            spectrum: None,
            sample_rate: settings.sample_rate,
            center_mhz: settings.center_hz as f64 / 1e6,
        };
        let handle = std::thread::Builder::new()
            .name("datalink-receiver".into())
            .spawn(move || {
                let opened = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .and_then(|runtime| {
                        runtime
                            .block_on(IqAsyncSource::from_device_config(&device))
                            .map(|source| (runtime, source))
                            .map_err(|e| e.to_string())
                    });
                match opened {
                    Ok((runtime, source)) => {
                        let _ = ready_tx.send(Ok(()));
                        worker.run(runtime, source, inbox);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| DatalinkReceiverError::Source(e.to_string()))?;
        ready_rx
            .recv()
            .map_err(|_| DatalinkReceiverError::Source("the receiver ended while opening".into()))?
            .map_err(DatalinkReceiverError::Source)?;
        Ok(Arc::new(Self {
            commands: Mutex::new(Some(commands)),
            worker: Mutex::new(Some(handle)),
            counts,
        }))
    }

    /// Applied without interrupting the samples.
    pub fn set_gain(&self, gain: DatalinkGain) -> Result<(), DatalinkReceiverError> {
        let (reply, answer) = mpsc::channel();
        self.send(Command::Gain(gain.into(), reply))?;
        answer
            .recv()
            .map_err(|_| DatalinkReceiverError::Stopped)?
            .map_err(DatalinkReceiverError::Refused)
    }

    /// The captured band's spectrum through `on_spectrum`: `size` points,
    /// `lines_per_second`; `stop_spectrum` when hidden.
    pub fn start_spectrum(
        &self,
        size: u32,
        lines_per_second: f64,
    ) -> Result<(), DatalinkReceiverError> {
        self.send(Command::Spectrum(Some((size as usize, lines_per_second))))
    }

    pub fn stop_spectrum(&self) -> Result<(), DatalinkReceiverError> {
        self.send(Command::Spectrum(None))
    }

    pub fn counts(&self) -> DatalinkCounts {
        self.counts
            .lock()
            .map(|c| c.clone())
            .unwrap_or(DatalinkCounts {
                frames: 0,
                messages: 0,
            })
    }

    /// Stops and waits for the thread (`on_stopped` called, device freed).
    pub fn stop(&self) {
        if let Some(commands) = self.commands.lock().ok().and_then(|mut c| c.take()) {
            let _ = commands.send(Command::Stop);
        }
        if let Some(worker) = self.worker.lock().ok().and_then(|mut w| w.take()) {
            let _ = worker.join();
        }
    }
}

impl DatalinkReceiver {
    fn send(&self, command: Command) -> Result<(), DatalinkReceiverError> {
        let guard = self
            .commands
            .lock()
            .map_err(|_| DatalinkReceiverError::Stopped)?;
        guard
            .as_ref()
            .ok_or(DatalinkReceiverError::Stopped)?
            .send(command)
            .map_err(|_| DatalinkReceiverError::Stopped)
    }
}

impl Drop for DatalinkReceiver {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    decoder: Decoder,
    listener: Arc<dyn DatalinkListener>,
    counts: Arc<Mutex<DatalinkCounts>>,
    spectrum: Option<SpectrumTap>,
    sample_rate: u32,
    center_mhz: f64,
}

impl Worker {
    fn run(
        mut self,
        runtime: tokio::runtime::Runtime,
        mut source: IqAsyncSource,
        inbox: Receiver<Command>,
    ) {
        loop {
            loop {
                match inbox.try_recv() {
                    Ok(Command::Stop) | Err(TryRecvError::Disconnected) => {
                        self.listener.on_stopped();
                        return;
                    }
                    Ok(Command::Gain(gain, reply)) => {
                        let _ = reply.send(source.set_gain(gain).map_err(|e| e.to_string()));
                    }
                    Ok(Command::Spectrum(settings)) => {
                        self.spectrum = settings.map(|(size, lines)| SpectrumTap::new(size, lines));
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            let samples = match runtime.block_on(source.next()) {
                Some(Ok(samples)) => samples,
                Some(Err(e)) => {
                    self.listener.on_error(e.to_string());
                    self.listener.on_stopped();
                    return;
                }
                None => {
                    self.listener.on_stopped();
                    return;
                }
            };
            if let Some(line) = self
                .spectrum
                .as_mut()
                .and_then(|tap| tap.feed(&samples, self.sample_rate, self.center_mhz))
            {
                self.listener
                    .on_spectrum(line.center_mhz, line.sample_rate, line.power_db);
            }
            for event in self.decoder.process(&samples) {
                match datalink::wire::to_json(&event, None) {
                    Ok(json) => self.listener.on_message(json),
                    Err(e) => self.listener.on_error(format!("serialisation failed: {e}")),
                }
            }
            if let Ok(mut counts) = self.counts.lock() {
                let c = self.decoder.counts();
                counts.frames = c.frames;
                counts.messages = c.messages;
            }
        }
    }
}
