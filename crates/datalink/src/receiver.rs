//! Datalink from I/Q samples, whatever their source: VHF ACARS and VDL
//! Mode 2 channels decoded from one stream, into the events the command
//! line writes.
//!
//! [`plan`] places a device's centre to take a region's channels;
//! [`DatalinkReceiver`] then takes chunks of samples and returns events.

use std::time::{SystemTime, UNIX_EPOCH};

use acars::decode::acars::{parse_acars_frame, MessageDirection};
use acars::decode::avlc::parse_avlc_frame;
use acars::demod::vdl2::{Vdl2Channel, SYMBOL_RATE};
use acars::demod::vhf::VhfChannel;
use desperado::dsp::channelizer::Channelizer;
use num_complex::Complex;

use crate::event::{
    Bearer, DecodedEvent, ProtocolMessage, ReceiverMetadata, SourceClass, SourceMetadata,
};
use crate::normalize::aircraft_summary;

/// A datalink service carried on VHF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Service {
    /// Classic ACARS: 2400 bit/s MSK, amplitude modulated, 25 kHz channels.
    Acars,
    /// VDL Mode 2: 31.5 kbit/s D8PSK, 25 kHz channels.
    Vdl2,
}

/// Where the receiver is: each region uses its own channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Region {
    Europe,
    /// The United States and Canada.
    NorthAmerica,
    /// Every channel known anywhere.
    World,
}

impl Region {
    /// The region of a country (ISO 3166 code).
    pub fn of_country(code: &str) -> Self {
        const EUROPE: &[&str] = &[
            "AD", "AL", "AT", "BA", "BE", "BG", "BY", "CH", "CY", "CZ", "DE", "DK", "EE", "ES",
            "FI", "FO", "FR", "GB", "GI", "GR", "HR", "HU", "IE", "IS", "IT", "LI", "LT", "LU",
            "LV", "MC", "MD", "ME", "MK", "MT", "NL", "NO", "PL", "PT", "RO", "RS", "SE", "SI",
            "SK", "SM", "UA", "VA", "XK",
        ];
        match code.to_ascii_uppercase().as_str() {
            "US" | "CA" => Self::NorthAmerica,
            c if EUROPE.contains(&c) => Self::Europe,
            _ => Self::World,
        }
    }
}

impl Service {
    /// The channels used in a region (Hz), most used first.
    pub fn channels(self, region: Region) -> &'static [u32] {
        match (self, region) {
            (Self::Acars, Region::Europe) => &[131_725_000, 131_525_000, 131_825_000, 131_850_000],
            (Self::Acars, Region::NorthAmerica) => &[
                131_550_000,
                130_025_000,
                129_125_000,
                130_425_000,
                130_450_000,
                131_125_000,
            ],
            (Self::Acars, Region::World) => &[
                131_550_000,
                131_725_000,
                131_525_000,
                129_125_000,
                130_025_000,
                131_450_000,
                131_825_000,
                131_850_000,
            ],
            (Self::Vdl2, Region::Europe) => &[
                136_975_000,
                136_725_000,
                136_775_000,
                136_875_000,
                136_825_000,
                136_675_000,
                136_900_000,
                136_850_000,
                136_925_000,
                136_950_000,
            ],
            (Self::Vdl2, Region::NorthAmerica) => &[
                136_975_000,
                136_650_000,
                136_700_000,
                136_750_000,
                136_800_000,
                136_100_000,
                136_300_000,
            ],
            (Self::Vdl2, Region::World) => &[
                136_975_000,
                136_725_000,
                136_775_000,
                136_875_000,
                136_825_000,
                136_650_000,
                136_700_000,
                136_750_000,
                136_800_000,
            ],
        }
    }

    fn bearer(self) -> Bearer {
        match self {
            Self::Acars => Bearer::Vhf,
            Self::Vdl2 => Bearer::Vdl2,
        }
    }

    /// The rate each channel is brought to: the demodulators' own (VDL2:
    /// ten samples per symbol; ACARS: what its filters are designed for).
    fn channel_rate(self) -> u32 {
        match self {
            Self::Acars => 125_000,
            Self::Vdl2 => SYMBOL_RATE * 10,
        }
    }
}

/// A device's centre and the channels it takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub center_hz: u32,
    pub channels: Vec<(Service, u32)>,
    /// The region's channels left out: the band is too narrow for them all.
    pub left_out: Vec<(Service, u32)>,
}

/// The share of the band used (its edges roll off), and half a channel.
const USABLE: f64 = 0.8;
const HALF_CHANNEL: u32 = 12_500;

/// Places a device's centre for `services` in `region` at `sample_rate`:
/// as many of their channels as the band holds (the most used first when
/// they do not all fit), none on the centre (an RTL-SDR's DC spike).
pub fn plan(services: &[Service], region: Region, sample_rate: u32) -> Plan {
    let wanted: Vec<(Service, u32)> = services
        .iter()
        .flat_map(|&s| s.channels(region).iter().map(move |&f| (s, f)))
        .collect();
    plan_channels(wanted, sample_rate)
}

/// The lowest sample rate taking all these channels (Hz), centre shifted
/// off them included; at least twice the demodulators' rate.
pub fn required_rate(channels: &[u32]) -> u32 {
    let low = channels.iter().min().copied().unwrap_or(0);
    let high = channels.iter().max().copied().unwrap_or(0);
    let span = ((high - low + 4 * HALF_CHANNEL) as f64 / USABLE).ceil() as u32;
    span.max(2 * Service::Acars.channel_rate())
}

/// Places a device's centre for these channels (the first preferred when
/// they do not all fit) at `sample_rate`, none on the centre.
pub fn plan_channels(mut wanted: Vec<(Service, u32)>, sample_rate: u32) -> Plan {
    let mut seen = std::collections::HashSet::new();
    wanted.retain(|c| seen.insert(*c));
    // Room for the channels' width and a shift off the centre.
    let width = (sample_rate as f64 * USABLE) as u32;
    let span = width.saturating_sub(4 * HALF_CHANNEL);
    // The window holding the most channels, preferring the most used.
    let mut sorted: Vec<u32> = wanted.iter().map(|&(_, f)| f).collect();
    sorted.sort_unstable();
    let weight = |f: u32| {
        let rank = wanted.iter().position(|&(_, g)| g == f).unwrap_or(0);
        1_000 - rank as i64
    };
    let mut best = (i64::MIN, sorted.first().copied().unwrap_or(0));
    for &low in &sorted {
        let score: i64 = sorted
            .iter()
            .filter(|&&f| f >= low && f - low <= span)
            .map(|&f| weight(f))
            .sum();
        if score > best.0 {
            best = (score, low);
        }
    }
    let low = best.1;
    let (channels, left_out): (Vec<_>, Vec<_>) = wanted
        .into_iter()
        .partition(|&(_, f)| f >= low && f - low <= span);
    let high = channels.iter().map(|&(_, f)| f).max().unwrap_or(low);
    let mut center_hz = (low + high) / 2;
    // Off any channel: halfway between two of the 25 kHz grid.
    if channels
        .iter()
        .any(|&(_, f)| f.abs_diff(center_hz) < HALF_CHANNEL)
    {
        center_hz += HALF_CHANNEL;
    }
    Plan {
        center_hz,
        channels,
        left_out,
    }
}

enum Demod {
    Acars(VhfChannel),
    Vdl2(Vdl2Channel),
}

/// One channel: brought to the demodulator's rate on its own (desperado's
/// channelizer: mixed, filtered, resampled), then demodulated.
struct Channel {
    service: Service,
    frequency: u32,
    channelizer: Channelizer,
    demod: Demod,
}

impl Channel {
    /// The frames of a chunk decoded into events.
    fn process(
        &mut self,
        iq: &[Complex<f32>],
        source: &SourceMetadata,
    ) -> (Counts, Vec<DecodedEvent>) {
        let mut counts = Counts::default();
        let mut events = Vec::new();
        let (service, frequency) = (self.service, self.frequency);
        for chunk in self.channelizer.process(iq) {
            for s in &chunk.samples {
                match &mut self.demod {
                    Demod::Acars(d) => {
                        for frame in d.process_sample(s.re, s.im) {
                            counts.frames += 1;
                            let Ok(message) =
                                parse_acars_frame(&frame.bytes, MessageDirection::Unknown)
                            else {
                                continue;
                            };
                            counts.messages += 1;
                            events.push(event(
                                source,
                                service,
                                frequency,
                                ProtocolMessage::Acars(Box::new(message)),
                                &frame.bytes,
                                None,
                            ));
                        }
                    }
                    Demod::Vdl2(d) => {
                        for frame in d.process_sample(s.re, s.im) {
                            counts.frames += 1;
                            let Ok(avlc) = parse_avlc_frame(&frame.bytes) else {
                                continue;
                            };
                            if !avlc.fcs_ok {
                                continue;
                            }
                            counts.messages += 1;
                            let signal = (
                                frame.signal_dbfs,
                                frame.noise_dbfs,
                                frame.ppm_error * frequency as f32 / 1e6,
                            );
                            events.push(event(
                                source,
                                service,
                                frequency,
                                ProtocolMessage::Avlc(Box::new(avlc)),
                                &frame.bytes,
                                Some(signal),
                            ));
                        }
                    }
                }
            }
        }
        (counts, events)
    }
}

/// A service's channels, close together. A wide band (an Airspy's) is
/// first brought down once around them, so that each channel works at a
/// fraction of the device's rate.
struct Group {
    narrow: Option<Channelizer>,
    channels: Vec<Channel>,
}

impl Group {
    /// Each channel's counts and events for a chunk, the channels decoded
    /// in parallel, one core each.
    fn process(
        &mut self,
        iq: &[Complex<f32>],
        source: &SourceMetadata,
    ) -> Vec<(Counts, Vec<DecodedEvent>)> {
        let narrow = self
            .narrow
            .as_mut()
            .map(|n| n.process(iq).swap_remove(0).samples);
        let input = narrow.as_deref().unwrap_or(iq);
        std::thread::scope(|scope| {
            let channels: Vec<_> = self
                .channels
                .iter_mut()
                .map(|channel| scope.spawn(move || channel.process(input, source)))
                .collect();
            channels.into_iter().filter_map(|h| h.join().ok()).collect()
        })
    }
}

/// What a receiver has decoded so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Frames out of the demodulators.
    pub frames: u64,
    /// Frames decoded into messages (VDL2: checksum good).
    pub messages: u64,
}

/// Datalink channels decoded from one stream of I/Q samples.
pub struct DatalinkReceiver {
    groups: Vec<Group>,
    source: SourceMetadata,
    counts: Counts,
}

impl DatalinkReceiver {
    /// Samples at `sample_rate` around `center_hz`; `name` labels the
    /// events' source. Refused when a channel lies outside the band.
    pub fn new(
        sample_rate: u32,
        center_hz: u32,
        channels: &[(Service, u32)],
        name: &str,
    ) -> Result<Self, String> {
        let half = (sample_rate as f64 / 2.0) as u32;
        if let Some(&(_, f)) = channels
            .iter()
            .find(|&&(_, f)| f.abs_diff(center_hz) + HALF_CHANNEL > half)
        {
            return Err(format!(
                "{:.3} MHz is outside the band ({:.3} MHz ± {:.3})",
                f as f64 / 1e6,
                center_hz as f64 / 1e6,
                half as f64 / 1e6
            ));
        }
        let mut groups = Vec::new();
        for service in [Service::Acars, Service::Vdl2] {
            let frequencies: Vec<u32> = channels
                .iter()
                .filter(|&&(s, _)| s == service)
                .map(|&(_, f)| f)
                .collect();
            if frequencies.is_empty() {
                continue;
            }
            let rate = service.channel_rate();
            let low = *frequencies.iter().min().unwrap_or(&center_hz);
            let high = *frequencies.iter().max().unwrap_or(&center_hz);
            let middle = (low + high) / 2;
            // Wide enough for the channels, with room for the filters.
            let narrow_rate = (2.5 * ((high - low) / 2 + 2 * HALF_CHANNEL) as f64 / rate as f64)
                .ceil()
                .max(1.0) as u32
                * rate;
            let (narrow, from_center, from_rate) = if 2 * narrow_rate <= sample_rate {
                let narrow = Channelizer::from_absolute_frequencies(
                    center_hz,
                    sample_rate,
                    narrow_rate,
                    &[middle],
                )?;
                (Some(narrow), middle, narrow_rate)
            } else {
                (None, center_hz, sample_rate)
            };
            let channels = frequencies
                .iter()
                .map(|&f| {
                    Ok(Channel {
                        service,
                        frequency: f,
                        channelizer: Channelizer::from_absolute_frequencies(
                            from_center,
                            from_rate,
                            rate,
                            &[f],
                        )?,
                        demod: match service {
                            Service::Acars => Demod::Acars(VhfChannel::new(rate as f32, 0.0)),
                            Service::Vdl2 => {
                                Demod::Vdl2(Vdl2Channel::new(rate as f32, 0.0, f as f32))
                            }
                        },
                    })
                })
                .collect::<Result<_, String>>()?;
            groups.push(Group { narrow, channels });
        }
        Ok(Self {
            groups,
            source: SourceMetadata {
                id: "sdr".into(),
                name: name.into(),
                class: SourceClass::Iq,
                format: None,
            },
            counts: Counts::default(),
        })
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// The events decoded from a chunk, stamped with the system time. The
    /// channels are decoded in parallel, one core each.
    pub fn process(&mut self, iq: &[Complex<f32>]) -> Vec<DecodedEvent> {
        let source = &self.source;
        let results: Vec<(Counts, Vec<DecodedEvent>)> = std::thread::scope(|scope| {
            let groups: Vec<_> = self
                .groups
                .iter_mut()
                .map(|group| scope.spawn(move || group.process(iq, source)))
                .collect();
            groups
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let mut events = Vec::new();
        for (counts, mut decoded) in results {
            self.counts.frames += counts.frames;
            self.counts.messages += counts.messages;
            events.append(&mut decoded);
        }
        events.sort_by(|a, b| {
            a.timestamp
                .partial_cmp(&b.timestamp)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        events
    }
}

fn event(
    source: &SourceMetadata,
    service: Service,
    frequency: u32,
    message: ProtocolMessage,
    bytes: &[u8],
    signal: Option<(f32, f32, f32)>,
) -> DecodedEvent {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    DecodedEvent {
        event: "message".to_string(),
        timestamp: Some(now),
        bearer: service.bearer(),
        source: source.clone(),
        receiver: Some(ReceiverMetadata {
            bearer: service.bearer(),
            channel_hz: Some(frequency),
            time_source: Some("system".into()),
            signal_dbfs: signal.map(|s| s.0),
            noise_dbfs: signal.map(|s| s.1),
            freq_offset_hz: signal.map(|s| s.2),
        }),
        aircraft: aircraft_summary(&message),
        kinematics: message.kinematics(),
        raw_frame_hex: Some(hex::encode(bytes)),
        message,
    }
}

#[cfg(test)]
mod rate_tests {
    use super::*;

    #[test]
    fn the_required_rate_takes_every_channel() {
        let channels = Service::Vdl2.channels(Region::Europe);
        let rate = required_rate(channels);
        let plan = plan(&[Service::Vdl2], Region::Europe, rate);
        assert!(plan.left_out.is_empty(), "{plan:?}");
        assert!(rate < 500_000, "{rate}");
        let one = plan_channels(
            vec![(Service::Vdl2, 136_975_000)],
            required_rate(&[136_975_000]),
        );
        assert_eq!(one.channels.len(), 1);
        assert_ne!(one.center_hz, 136_975_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_keep_channels_off_centre_and_in_band() {
        for (services, rate) in [
            (vec![Service::Acars], 2_400_000),
            (vec![Service::Vdl2], 2_400_000),
            (vec![Service::Acars, Service::Vdl2], 10_000_000),
        ] {
            let p = plan(&services, Region::Europe, rate);
            assert!(p.left_out.is_empty(), "{services:?}: {:?}", p.left_out);
            for &(_, f) in &p.channels {
                assert!(f.abs_diff(p.center_hz) >= HALF_CHANNEL);
                assert!(f.abs_diff(p.center_hz) + HALF_CHANNEL <= rate / 2);
            }
            DatalinkReceiver::new(rate, p.center_hz, &p.channels, "test").unwrap();
        }
    }

    #[test]
    fn both_services_do_not_fit_an_rtlsdr() {
        let p = plan(&[Service::Acars, Service::Vdl2], Region::Europe, 2_400_000);
        assert!(!p.left_out.is_empty());
        // VDL2 has more channels: they are kept.
        assert!(p.channels.iter().all(|&(s, _)| s == Service::Vdl2));
    }
}
