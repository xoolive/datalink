//! A recording decoded by `DatalinkReceiver`, as a device would feed it:
//! one JSON event per line, counts and speed at the end.
//!
//!     cargo run --release --example receiver_file --features receiver -- \
//!         gqrx_20260518_114025_136500000_1800000_fc.raw.zst vdl2 [europe|world]
//!
//! `--rate R F…` decodes as a device sampling at R around those channels
//! only would (the recording brought down to it first):
//!
//!     … gqrx_…_fc.raw.zst vdl2 --rate 250000 136725000

use std::time::Instant;

use datalink::receiver::{plan, plan_channels, DatalinkReceiver, Region, Service};
use desperado::dsp::channelizer::Channelizer;
use desperado::{IqFormat, IqSource};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = args.first().ok_or("a recording (GQRX name)")?;
    let services: Vec<Service> = match args.get(1).map(String::as_str) {
        Some("acars") => vec![Service::Acars],
        Some("both") => vec![Service::Acars, Service::Vdl2],
        _ => vec![Service::Vdl2],
    };
    let region = match args.get(2).map(String::as_str) {
        Some("world") => Region::World,
        Some("na") => Region::NorthAmerica,
        _ => Region::Europe,
    };
    let meta = desperado::capture::parse_capture_filename(path).ok_or("not a GQRX-style name")?;
    let (center, rate) = (
        meta.center_freq_hz.ok_or("centre unknown")?,
        meta.sample_rate_hz.ok_or("rate unknown")?,
    );
    // The region's channels within the recording's band (its centre is
    // given; a device's would come from `plan`).
    let wanted = plan(&services, region, rate);
    let channels: Vec<_> = services
        .iter()
        .flat_map(|&s| s.channels(region).iter().map(move |&f| (s, f)))
        .filter(|&(_, f)| f.abs_diff(center) + 12_500 <= (rate as f64 * 0.45) as u32)
        .collect();
    eprintln!(
        "{} channels around {:.3} MHz (a device would be centred on {:.4} MHz)",
        channels.len(),
        center as f64 / 1e6,
        wanted.center_hz as f64 / 1e6
    );
    // A device at a lower rate, on some channels: the recording brought
    // down to its band first.
    let mut device: Option<(Channelizer, u32)> = None;
    let (channels, mut receiver) = if let Some(i) = args.iter().position(|a| a == "--rate") {
        let device_rate: u32 = args.get(i + 1).ok_or("--rate R F…")?.parse()?;
        let wanted: Vec<(Service, u32)> = args[i + 2..]
            .iter()
            .filter_map(|f| f.parse().ok())
            .map(|f| (services[0], f))
            .collect();
        let tuned = plan_channels(wanted, device_rate);
        eprintln!(
            "as a device at {device_rate} S/s on {:.4} MHz: {} channels, {} left out",
            tuned.center_hz as f64 / 1e6,
            tuned.channels.len(),
            tuned.left_out.len()
        );
        device = Some((
            Channelizer::from_absolute_frequencies(center, rate, device_rate, &[tuned.center_hz])?,
            device_rate,
        ));
        let receiver = DatalinkReceiver::new(device_rate, tuned.center_hz, &tuned.channels, path)?;
        (tuned.channels, receiver)
    } else {
        let receiver = DatalinkReceiver::new(rate, center, &channels, path)?;
        (channels, receiver)
    };
    let _ = &channels;
    let source = IqSource::from_file(
        path,
        center,
        rate,
        262_144,
        meta.format.unwrap_or(IqFormat::Cf32),
    )?;
    let started = Instant::now();
    let mut samples = 0usize;
    for chunk in source {
        let chunk = chunk?;
        samples += chunk.len();
        let events = match device.as_mut() {
            Some((channelizer, _)) => {
                let narrow = channelizer.process(&chunk).swap_remove(0).samples;
                receiver.process(&narrow)
            }
            None => receiver.process(&chunk),
        };
        for event in events {
            println!("{}", datalink::wire::to_json(&event, None)?);
        }
    }
    let seconds = samples as f64 / rate as f64;
    let elapsed = started.elapsed().as_secs_f64();
    let counts = receiver.counts();
    eprintln!(
        "{} frames, {} messages; {seconds:.1} s of signal in {elapsed:.1} s ({:.1}× real time)",
        counts.frames,
        counts.messages,
        seconds / elapsed
    );
    Ok(())
}
