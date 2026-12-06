//! A recording decoded by `DatalinkReceiver`, as a device would feed it:
//! one JSON event per line, counts and speed at the end.
//!
//!     cargo run --release --example receiver_file --features receiver -- \
//!         gqrx_20260518_114025_136500000_1800000_fc.raw.zst vdl2 [europe|world]

use std::time::Instant;

use datalink::receiver::{plan, DatalinkReceiver, Region, Service};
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
    let mut receiver = DatalinkReceiver::new(rate, center, &channels, path)?;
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
        for event in receiver.process(&chunk) {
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
