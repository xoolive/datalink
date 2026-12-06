//! Decodes datalink from a device for a while, through the Swift-facing
//! receiver: `live <device URI> <acars|vdl2|both|vdl2:Hz,Hz…> <rate, 0: the least> <seconds> [country]`.

use std::sync::Arc;

use datalink_ffi::receiver::*;

struct Print;

impl DatalinkListener for Print {
    fn on_message(&self, json: String) {
        println!("{json}");
    }
    fn on_error(&self, message: String) {
        eprintln!("error: {message}");
    }
    fn on_spectrum(&self, _: f64, _: u32, _: Vec<f32>) {}
    fn on_stopped(&self) {
        eprintln!("stopped");
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let services = match args[2].as_str() {
        "acars" => vec![DatalinkService::Acars],
        "vdl2" => vec![DatalinkService::Vdl2],
        _ => vec![DatalinkService::Acars, DatalinkService::Vdl2],
    };
    // `vdl2:136775000,136975000`: these channels, at the rate they need (rate 0).
    let chosen: Vec<DatalinkChannel> = args[2]
        .strip_prefix("vdl2:")
        .map(|list| {
            list.split(',')
                .filter_map(|f| f.parse().ok())
                .map(|frequency_hz| DatalinkChannel {
                    service: DatalinkService::Vdl2,
                    frequency_hz,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut rate: u32 = args[3].parse()?;
    if rate == 0 {
        rate = datalink_required_rate(chosen.clone()).max(240_000);
    }
    let plan = if chosen.is_empty() {
        datalink_plan(services, args.get(5).cloned(), rate)
    } else {
        datalink_plan_channels(chosen, rate)
    };
    eprintln!(
        "{:.4} MHz at {rate} S/s, {} channels, {} left out",
        plan.center_hz as f64 / 1e6,
        plan.channels.len(),
        plan.left_out.len()
    );
    let receiver = DatalinkReceiver::start(
        DatalinkSettings {
            device: args[1].clone(),
            sample_rate: rate,
            center_hz: plan.center_hz,
            channels: plan.channels,
            name: "live".into(),
        },
        Arc::new(Print),
    )?;
    std::thread::sleep(std::time::Duration::from_secs(args[4].parse()?));
    eprintln!("{:?}", receiver.counts());
    receiver.stop();
    Ok(())
}
