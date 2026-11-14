//! VDL Mode 2 frontend.
//!
//! This module implements the `datalink vdl2` command: open a file or SDR
//! source, channelize configured VDL2 frequencies, demodulate D8PSK bursts,
//! parse AVLC frames, and emit normalized JSONL or Redis messages. Configuration
//! can come from CLI options or from the merged receiver TOML model.
//!
//! ## Default scan channels
//!
//! These channels are used when no explicit channel list is configured and the
//! source bandwidth metadata is too narrow or unavailable for automatic channel
//! selection.
//!
//! | Frequency | Support |
//! |---:|---|
//! | 136.650 MHz | USA ARINC |
//! | 136.675 MHz | Europe ARINC |
//! | 136.725 MHz | Europe ARINC |
//! | 136.775 MHz | Europe SITA |
//! | 136.825 MHz | Europe ARINC |
//! | 136.875 MHz | Europe SITA |
//! | 136.975 MHz | Worldwide common signalling channel |
//!
//! ## Known VDL Mode 2 channels
//!
//! The automatic channel selector chooses from this list when a source center
//! frequency and sample rate are known. The list is based on the SIGIDWiki
//! VDL-M2 table, the Airframes technology docs, ACARS Online notes, and
//! captured Airframes.io message counts, and the November 5, 2026 community
//! report at <https://acars-vdl2.groups.io/g/main/message/7405>.
//! The scan list includes historical and announced channels, not just currently
//! active channels. The report describes progressive European expansion from
//! January 2027 and 136.675 MHz becoming a guard channel. This is not independently
//! verified here; retain 136.675 MHz for current use and historical replay.
//! No automatic date/region switch is applied; fallback defaults are unchanged.
//!
//! | Frequency | Support |
//! |---:|---|
//! | 136.100 MHz | USA ARINC |
//! | 136.300 MHz | USA (November 2026 forum report) |
//! | 136.650 MHz | USA ARINC |
//! | 136.675 MHz | Europe ARINC |
//! | 136.700 MHz | Historically listed USA; Europe announced from January 2027 |
//! | 136.725 MHz | Europe ARINC |
//! | 136.750 MHz | Historically listed USA; Europe announced from January 2027 |
//! | 136.775 MHz | Europe SITA |
//! | 136.800 MHz | USA; Europe announced from January 2027 |
//! | 136.825 MHz | Europe ARINC |
//! | 136.850 MHz | Europe in November 2026 report; historically listed North America |
//! | 136.875 MHz | Europe SITA |
//! | 136.900 MHz | European secondary channel |
//! | 136.925 MHz | Europe announced from January 2027 |
//! | 136.950 MHz | Europe announced from January 2027 |
//! | 136.975 MHz | Worldwide common signalling channel |

use crate::event::{
    Bearer, DecodedEvent, ProtocolMessage, ReceiverMetadata, SourceClass, SourceMetadata,
};
use crate::iq_pipeline::{collect_iq_frames, EventClock, FrameContext, IqPipeline};
use crate::source::{Address, Source};
use crate::util::{bytes_to_hex, expanduser, infer_capture_params, RedisPublisher};
use acars::decode::avlc::parse_avlc_frame;
use acars::demod::resample::{maybe_resample, ResampleAdapter};
use acars::demod::vdl2::{Vdl2Channel, SYMBOL_RATE};
use clap::Parser;
use desperado::dsp::channelizer::Channelizer;
use futures_util::StreamExt;
use serde::Deserialize;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::SystemTime;

const DEFAULT_CENTER_FREQ: u32 = 136_850_000;

/// Strongest VDL2 channels around the default 136.85 MHz center
/// With the default 1.05 Msps source rate these all fit in-band.
const DEFAULT_CHANNELS: &[u32] = &[
    // USA ARINC
    136_650_000,
    // Europe ARINC
    136_675_000,
    // Europe ARINC
    136_725_000,
    // Europe SITA
    136_775_000,
    // Europe ARINC
    136_825_000,
    // Europe SITA
    136_875_000,
    // Worldwide common signalling channel
    136_975_000,
];

/// Scan candidates including historical channels and the January 2027 European
/// expansion reported at https://acars-vdl2.groups.io/g/main/message/7405.
/// This is not a region/date-specific operational plan.
const KNOWN_VDL2_CHANNELS: &[u32] = &[
    // USA ARINC
    136_100_000,
    // USA, November 2026 forum report
    136_300_000,
    // USA ARINC
    136_650_000,
    // Europe ARINC
    136_675_000,
    // Historically listed USA; Europe announced from January 2027
    136_700_000,
    // Europe ARINC
    136_725_000,
    // Historically listed USA; Europe announced from January 2027
    136_750_000,
    // Europe SITA
    136_775_000,
    // USA; Europe announced from January 2027
    136_800_000,
    // Europe ARINC
    136_825_000,
    // Europe in November 2026 report; historically listed North America
    136_850_000,
    // Europe SITA
    136_875_000,
    // European secondary channel
    136_900_000,
    // Europe announced from January 2027
    136_925_000,
    136_950_000,
    // Worldwide common signalling channel
    136_975_000,
];

const DEFAULT_CHUNK_SIZE: usize = 65_536;

/// When no channels are explicitly configured, return known VDL2 channels that
/// fall within the recording's bandwidth. Falls back to DEFAULT_CHANNELS when
/// the bandwidth is too narrow or metadata is missing.
fn auto_channels(src: &Source) -> Vec<u32> {
    let center = src.center_freq_or(DEFAULT_CENTER_FREQ);
    let sr = src.sample_rate();
    let half_bw = (sr as f64 * 0.45) as u32;
    let lo = center.saturating_sub(half_bw);
    let hi = center.saturating_add(half_bw);
    let candidates: Vec<u32> = KNOWN_VDL2_CHANNELS
        .iter()
        .copied()
        .filter(|&ch| ch >= lo && ch <= hi)
        .collect();

    if candidates.is_empty() {
        DEFAULT_CHANNELS.to_vec()
    } else {
        candidates
    }
}

/// Internal VDL2 configuration after merging TOML, source URL, and CLI values.
#[derive(Debug, Default, Clone, Deserialize)]
pub(crate) struct Options {
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    verbose: bool,
    #[serde(default)]
    stations_file: Option<String>,
    #[serde(skip)]
    station_names: Option<datalink::wire::StationNames>,
    #[serde(default)]
    stats: bool,
    #[serde(default)]
    window_start_sec: Option<f64>,
    #[serde(default)]
    window_end_sec: Option<f64>,
    #[serde(default)]
    sync_threshold: Option<f32>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    center_freq: Option<u32>,
    #[serde(default)]
    sample_rate: Option<u32>,
    #[serde(default, alias = "channels")]
    channel: Option<Vec<u32>>,
    #[serde(default)]
    redis_url: Option<String>,
    #[serde(default)]
    redis_retry_interval: Option<u64>,
    #[serde(default)]
    source: Option<Source>,
}

/// Command-line options for the standalone `datalink vdl2` frontend.
#[derive(Debug, Default, Clone, Parser)]
#[command(about = "VDL2 frontend for I/Q and SDR inputs")]
pub(crate) struct Cli {
    /// Append decoded JSONL events to this file (use --verbose to also print them)
    #[arg(short, long)]
    output: Option<String>,
    /// Also print decoded events to stdout when --output is set
    #[arg(short, long)]
    verbose: bool,
    /// Override embedded station metadata with a reference TXT or JSON file
    #[arg(long)]
    stations_file: Option<String>,
    /// Print demod/decode counters to stderr at end
    #[arg(long)]
    stats: bool,
    /// Output lower bound (seconds into recording)
    #[arg(long)]
    window_start_sec: Option<f64>,
    /// Output upper bound (seconds into recording)
    #[arg(long)]
    window_end_sec: Option<f64>,
    /// Preamble sync threshold
    #[arg(long)]
    sync_threshold: Option<f32>,
    /// I/Q sample format for file input: cu8 (u8), cs8, cs16 (s16), cf32
    #[arg(long)]
    format: Option<String>,
    /// Center frequency in Hz for file and SDR sources (e.g. 131700000 or 131.7M)
    #[arg(long, value_parser = crate::source::parse_hz_arg)]
    center_freq: Option<u32>,
    /// Sample rate in samples/s for file and SDR sources (e.g. 1050000 or 1.05M)
    #[arg(long, value_parser = crate::source::parse_hz_arg)]
    sample_rate: Option<u32>,
    /// VDL2 channel frequencies in Hz (unit suffixes accepted, e.g. 136.975M)
    #[arg(long, num_args = 1.., value_parser = crate::source::parse_hz_arg)]
    channel: Option<Vec<u32>>,
    /// Publish decoded application messages to Redis pub/sub topics
    #[arg(long, value_name = "REDIS URL")]
    redis_url: Option<String>,
    /// Retry interval (seconds) when publishing to Redis fails; 0 disables retry
    #[arg(long)]
    redis_retry_interval: Option<u64>,
    /// Source URL: file://, rtlsdr://, airspy://, hackrf://, soapy://
    source: Option<Source>,
}

impl Options {
    fn apply_cli_overrides(&mut self, cli: Cli) {
        if cli.output.is_some() {
            self.output = cli.output;
        }
        if cli.verbose {
            self.verbose = true;
        }
        if cli.stations_file.is_some() {
            self.stations_file = cli.stations_file;
        }
        if cli.stats {
            self.stats = true;
        }
        if cli.window_start_sec.is_some() {
            self.window_start_sec = cli.window_start_sec;
        }
        if cli.window_end_sec.is_some() {
            self.window_end_sec = cli.window_end_sec;
        }
        if cli.sync_threshold.is_some() {
            self.sync_threshold = cli.sync_threshold;
        }
        if cli.format.is_some() {
            self.format = cli.format;
        }
        if cli.center_freq.is_some() {
            self.center_freq = cli.center_freq;
        }
        if cli.sample_rate.is_some() {
            self.sample_rate = cli.sample_rate;
        }
        if cli.channel.is_some() {
            self.channel = cli.channel;
        }
        if cli.redis_url.is_some() {
            self.redis_url = cli.redis_url;
        }
        if cli.redis_retry_interval.is_some() {
            self.redis_retry_interval = cli.redis_retry_interval;
        }
        if cli.source.is_some() {
            self.source = cli.source;
        }
        apply_source_overrides(self);
    }
}

#[derive(Default)]
struct DecodeStats {
    demod_frames: u64,
    avlc_ok: u64,
    avlc_fcs_ok: u64,
    avlc_fcs_fail: u64,
    avlc_parse_fail: u64,
}

/// Run the standalone VDL2 frontend from CLI arguments.
pub(crate) async fn run(cli: Cli) -> anyhow::Result<()> {
    let mut options = Options::default();
    options.apply_cli_overrides(cli);

    anyhow::ensure!(
        options.source.is_some(),
        "missing source; pass an explicit source such as file://capture.rtl, -, or rtlsdr://"
    );
    run_options(options, "vdl2").await
}

async fn run_options(mut options: Options, stats_name: &str) -> anyhow::Result<()> {
    if let Some(path) = &options.stations_file {
        options.station_names = Some(datalink::wire::StationNames::load(expanduser(path))?);
    }
    let mut output = if let Some(path) = options.output.as_deref() {
        Some(crate::util::append_jsonl(path)?)
    } else {
        None
    };
    let mut redis = if let Some(url) = options.redis_url.as_deref() {
        Some(
            RedisPublisher::connect_with_prefix(
                url,
                options.redis_retry_interval.unwrap_or(5),
                "datalink vdl2",
            )
            .await?,
        )
    } else {
        None
    };

    let mut total = DecodeStats::default();
    let src = options.source.as_ref().expect("source checked before run");
    let source_meta = SourceMetadata {
        id: "vdl2_cli".into(),
        name: src.label(),
        class: SourceClass::Iq,
        format: None,
    };
    let stats = decode_source(
        src,
        &options,
        output.as_mut(),
        redis.as_mut(),
        None,
        &source_meta,
        Bearer::Vdl2,
    )
    .await?;
    total.demod_frames += stats.demod_frames;
    total.avlc_ok += stats.avlc_ok;
    total.avlc_fcs_ok += stats.avlc_fcs_ok;
    total.avlc_fcs_fail += stats.avlc_fcs_fail;
    total.avlc_parse_fail += stats.avlc_parse_fail;

    if let Some(w) = output.as_mut() {
        w.flush()?;
    }
    if options.stats {
        eprintln!(
            "{} stats: demod_frames={} avlc_ok={} avlc_fcs_ok={} avlc_fcs_fail={} avlc_parse_fail={}",
            stats_name, total.demod_frames, total.avlc_ok, total.avlc_fcs_ok, total.avlc_fcs_fail, total.avlc_parse_fail
        );
    }

    Ok(())
}

fn apply_source_overrides(options: &mut Options) {
    let Some(source) = options.source.as_mut() else {
        return;
    };
    if options.center_freq.is_some() {
        source.center_freq = options.center_freq;
    }
    if options.sample_rate.is_some() {
        source.sample_rate = options.sample_rate;
    }
    if options.channel.is_some() {
        source.channels = options.channel.clone();
    }
    if options.format.is_some() {
        source.format = options.format.clone();
    }
}

/// Decode a VDL2 file source and collect common decoded events for merged mode.
pub(crate) async fn decode_file_values(
    file: &str,
    format: Option<&str>,
    center_freq: Option<u32>,
    sample_rate: Option<u32>,
    channels: Option<&[u32]>,
    source_meta: &SourceMetadata,
    receiver_bearer: Bearer,
) -> anyhow::Result<Vec<DecodedEvent>> {
    let src = Source {
        address: Address::File {
            file: file.to_string(),
        },
        name: None,
        center_freq,
        sample_rate,
        channels: channels.map(<[u32]>::to_vec),
        gain: None,
        bias_tee: None,
        amp_enable: None,
        rf_gain: None,
        lna_gain: None,
        mixer_gain: None,
        vga_gain: None,
        format: format.map(str::to_string),
    };
    let options = Options {
        source: Some(src.clone()),
        ..Options::default()
    };
    let mut out = Vec::new();
    decode_source(
        &src,
        &options,
        None,
        None,
        Some(&mut out),
        source_meta,
        receiver_bearer,
    )
    .await?;
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn decode_source(
    src: &Source,
    options: &Options,
    mut output: Option<&mut BufWriter<File>>,
    mut redis: Option<&mut RedisPublisher>,
    mut collect: Option<&mut Vec<DecodedEvent>>,
    source_meta: &SourceMetadata,
    receiver_bearer: Bearer,
) -> anyhow::Result<DecodeStats> {
    if let Address::File { file } = &src.address {
        if file.to_ascii_lowercase().ends_with(".wav") {
            return decode_wav_source(
                src,
                file,
                options,
                output,
                redis,
                collect,
                source_meta,
                receiver_bearer,
            )
            .await;
        }
    }

    let effective_src = effective_file_source(src, None);
    let center_freq = effective_src.center_freq_or(DEFAULT_CENTER_FREQ);
    let raw_sample_rate = effective_src.sample_rate();
    let channels = effective_src.channels_with(auto_channels);
    let sync_threshold = options.sync_threshold.unwrap_or(3.2);
    let demod_sample_rate = SYMBOL_RATE * 100; // 1.05 Msps, then Vdl2Channel decimates to 105 ksps.
    let mut channelizer = Channelizer::from_absolute_frequencies(
        center_freq,
        raw_sample_rate,
        demod_sample_rate,
        &channels,
    )
    .map_err(|err| anyhow::anyhow!(err))?;

    let mut demods: Vec<Vdl2Channel> = channels
        .iter()
        .map(|&ch_freq| {
            let mut d = Vdl2Channel::new(demod_sample_rate as f32, 0.0, ch_freq as f32);
            d.set_sync_threshold(sync_threshold);
            d
        })
        .collect();

    let mut stream = open_source(&effective_src).await?;
    let run_start = if matches!(&effective_src.address, Address::File { .. }) {
        EventClock::Samples(SystemTime::now())
    } else {
        EventClock::System
    };
    let mut sample_indices = vec![0_u64; channels.len()];
    let mut stats = DecodeStats::default();
    // Retain the subscriber during synchronous DSP work. Recreating ctrl_c()
    // inside select drops it whenever a chunk wins and loses signals that
    // arrive between reads. Poll shutdown first so registration is not starved.
    let shutdown = tokio::signal::ctrl_c();
    tokio::pin!(shutdown);

    let run_result: anyhow::Result<()> = async {
        while let Some(chunk_result) = tokio::select! {
            biased;
            signal = &mut shutdown => {
                signal?;
                None
            },
            chunk = stream.next() => chunk,
        } {
            let chunk = chunk_result?;
            for channel_chunk in channelizer.process(&chunk) {
                let idx = channel_chunk.channel_index;
                for sample in channel_chunk.samples {
                    let one = std::slice::from_mut(&mut demods[idx]);
                    let mut passthrough = ResampleAdapter::new(None);
                    let mut pipeline = IqPipeline::new(
                        &mut passthrough,
                        one,
                        &mut sample_indices[idx],
                        demod_sample_rate,
                        run_start,
                    );
                    let frames =
                        collect_iq_frames(&mut pipeline, sample.re, sample.im, |d, re, im| {
                            Ok(d.process_sample(re, im))
                        })?;
                    for (mut ctx, demod_frame) in frames {
                        ctx.channel_index = idx;
                        handle_avlc_frame(
                            &channels,
                            options,
                            output.as_deref_mut(),
                            redis.as_deref_mut(),
                            collect.as_deref_mut(),
                            &mut stats,
                            ctx,
                            demod_frame,
                            source_meta,
                            receiver_bearer,
                        )
                        .await?;
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    let stop_result = if matches!(effective_src.address, Address::File { .. }) {
        Ok(())
    } else {
        stream.stop().await
    };
    run_result?;
    stop_result?;
    Ok(stats)
}

/// Parse one demodulated AVLC frame and emit it to configured sinks.
#[allow(clippy::too_many_arguments)]
async fn handle_avlc_frame(
    channels: &[u32],
    options: &Options,
    output: Option<&mut BufWriter<File>>,
    redis: Option<&mut RedisPublisher>,
    mut collect: Option<&mut Vec<DecodedEvent>>,
    stats: &mut DecodeStats,
    ctx: FrameContext,
    demod_frame: acars::demod::vdl2::DemodFrame,
    source_meta: &SourceMetadata,
    receiver_bearer: Bearer,
) -> anyhow::Result<()> {
    stats.demod_frames += 1;
    match parse_avlc_frame(&demod_frame.bytes) {
        Ok(avlc) => {
            stats.avlc_ok += 1;
            if avlc.fcs_ok {
                stats.avlc_fcs_ok += 1;
            } else {
                stats.avlc_fcs_fail += 1;
            }
            if !avlc.fcs_ok {
                return Ok(());
            }
            if !in_window(
                ctx.seconds_into_recording,
                options.window_start_sec,
                options.window_end_sec,
            ) {
                return Ok(());
            }

            let pmsg = ProtocolMessage::Avlc(Box::new(avlc));

            let event = DecodedEvent {
                event: "message".to_string(),
                timestamp: Some(ctx.timestamp_unix),
                bearer: receiver_bearer,
                source: source_meta.clone(),
                receiver: Some(ReceiverMetadata {
                    bearer: receiver_bearer,
                    channel_hz: Some(channels[ctx.channel_index]),
                    time_source: Some(ctx.time_source.into()),
                    signal_dbfs: Some(demod_frame.signal_dbfs),
                    noise_dbfs: Some(demod_frame.noise_dbfs),
                    freq_offset_hz: Some(
                        demod_frame.ppm_error * channels[ctx.channel_index] as f32 / 1_000_000.0,
                    ),
                }),
                aircraft: crate::merged::aircraft_summary(&pmsg),
                kinematics: pmsg.kinematics(),
                raw_frame_hex: Some(bytes_to_hex(&demod_frame.bytes)),
                message: pmsg,
            };

            if let Some(values) = collect.as_mut() {
                values.push(event);
            } else {
                let line = datalink::wire::to_json(&event, options.station_names.as_ref())?;
                emit_json_line(
                    output,
                    redis,
                    crate::util::redis_topic_for_record(&event.message),
                    &line,
                    options.verbose,
                )
                .await?;
            }
        }
        Err(_err) => {
            stats.avlc_parse_fail += 1;
        }
    }
    Ok(())
}

async fn emit_json_line(
    output: Option<&mut BufWriter<File>>,
    redis: Option<&mut RedisPublisher>,
    topic: &str,
    line: &str,
    verbose: bool,
) -> anyhow::Result<()> {
    let print = output.is_none() || verbose;
    persist_json_line(output, line)?;
    if let Some(redis) = redis {
        redis.publish(topic, line).await;
    }
    // Do not show a record before the configured Redis publication completes.
    // File persistence is first and remains independent of a delayed Redis ACK.
    if print {
        writeln!(std::io::stdout().lock(), "{line}")?;
    }
    Ok(())
}

fn persist_json_line(output: Option<&mut BufWriter<File>>, line: &str) -> anyhow::Result<()> {
    if let Some(writer) = output {
        writeln!(writer, "{line}")?;
        writer.flush()?;
    }
    Ok(())
}

#[cfg(test)]
fn write_json_line(
    output: Option<&mut BufWriter<File>>,
    line: &str,
    verbose: bool,
) -> anyhow::Result<()> {
    write_json_line_to(output, &mut std::io::stdout().lock(), line, verbose)
}

#[cfg(test)]
fn write_json_line_to<W: Write>(
    output: Option<&mut BufWriter<File>>,
    stdout: &mut W,
    line: &str,
    verbose: bool,
) -> anyhow::Result<()> {
    let print = output.is_none() || verbose;
    persist_json_line(output, line)?;
    if print {
        writeln!(stdout, "{line}")?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn decode_wav_source(
    src: &Source,
    file: &str,
    options: &Options,
    mut output: Option<&mut BufWriter<File>>,
    mut redis: Option<&mut RedisPublisher>,
    mut collect: Option<&mut Vec<DecodedEvent>>,
    source_meta: &SourceMetadata,
    receiver_bearer: Bearer,
) -> anyhow::Result<DecodeStats> {
    let mut reader = hound::WavReader::open(expanduser(file))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.channels == 2, "VDL2 WAV input must be stereo I/Q");
    anyhow::ensure!(
        spec.sample_format == hound::SampleFormat::Int && spec.bits_per_sample == 16,
        "VDL2 WAV input currently supports 16-bit PCM stereo I/Q"
    );
    let raw_sample_rate = spec.sample_rate;
    let effective_src = effective_file_source(src, Some(raw_sample_rate));
    let center_freq = effective_src.center_freq_or(DEFAULT_CENTER_FREQ);
    let channels = effective_src.channels_with(auto_channels);
    let sync_threshold = options.sync_threshold.unwrap_or(3.2);
    let vdl2_decimated_rate = SYMBOL_RATE * 10;
    let (sample_rate, resample_rs) = maybe_resample(raw_sample_rate, vdl2_decimated_rate);
    let mut adapter = ResampleAdapter::new(resample_rs);
    let mut demods: Vec<Vdl2Channel> = channels
        .iter()
        .map(|&ch_freq| {
            let mut d = Vdl2Channel::new(
                sample_rate as f32,
                ch_freq as f32 - center_freq as f32,
                ch_freq as f32,
            );
            d.set_sync_threshold(sync_threshold);
            d
        })
        .collect();
    let run_start = SystemTime::now();
    let mut sample_index: u64 = 0;
    let mut stats = DecodeStats::default();
    let mut samples = reader.samples::<i16>();
    while let (Some(i), Some(q)) = (samples.next(), samples.next()) {
        let i = i? as f32 / 32768.0;
        let q = q? as f32 / 32768.0;
        let mut pipeline = IqPipeline::new(
            &mut adapter,
            &mut demods,
            &mut sample_index,
            sample_rate,
            run_start,
        );
        let frames =
            collect_iq_frames(
                &mut pipeline,
                i,
                q,
                |d, re, im| Ok(d.process_sample(re, im)),
            )?;
        for (ctx, demod_frame) in frames {
            handle_avlc_frame(
                &channels,
                options,
                output.as_deref_mut(),
                redis.as_deref_mut(),
                collect.as_deref_mut(),
                &mut stats,
                ctx,
                demod_frame,
                source_meta,
                receiver_bearer,
            )
            .await?;
        }
    }
    Ok(stats)
}

fn effective_file_source(src: &Source, sample_rate_override: Option<u32>) -> Source {
    let inferred = file_source_path(src).and_then(infer_capture_params);
    let mut effective_src = src.clone();
    if effective_src.center_freq.is_none() {
        effective_src.center_freq = inferred.map(|params| params.center_freq);
    }
    effective_src.sample_rate = sample_rate_override
        .or(effective_src.sample_rate)
        .or_else(|| inferred.and_then(|params| params.sample_rate));
    if effective_src.format.is_none() {
        effective_src.format =
            inferred.and_then(|params| params.format.map(|format| format.to_string()));
    }
    effective_src
}

fn file_source_path(src: &Source) -> Option<&str> {
    match &src.address {
        Address::File { file } => Some(file.as_str()),
        _ => None,
    }
}

/// Open a VDL2-compatible file, stdin, or SDR source as an async I/Q stream.
pub(crate) async fn open_source(src: &Source) -> anyhow::Result<desperado::IqAsyncSource> {
    use desperado::{DeviceConfig, IqAsyncSource};

    let center_freq = src.center_freq_or(DEFAULT_CENTER_FREQ);
    let sample_rate = src.sample_rate();
    match &src.address {
        Address::File { file } if file == "-" => Ok(IqAsyncSource::from_stdin(
            center_freq,
            sample_rate,
            DEFAULT_CHUNK_SIZE,
            src.iq_format()?,
        )),
        Address::File { file } => Ok(IqAsyncSource::from_file(
            expanduser(file),
            center_freq,
            sample_rate,
            DEFAULT_CHUNK_SIZE,
            src.iq_format()?,
        )
        .await?),
        #[cfg(feature = "rtlsdr")]
        Address::Rtlsdr { device, serial } => {
            let selector = if let Some(serial) = serial {
                desperado::rtlsdr::DeviceSelector::Filter {
                    manufacturer: None,
                    product: None,
                    serial: Some(serial.clone()),
                }
            } else {
                desperado::rtlsdr::DeviceSelector::Index(device.unwrap_or(0))
            };
            let cfg = desperado::rtlsdr::RtlSdrConfig {
                device: selector,
                center_freq,
                sample_rate,
                gain: src.gain_or(desperado::Gain::Manual(49.6)),
                bias_tee: src.bias_tee.unwrap_or(false),
                freq_correction_ppm: 0,
            };
            Ok(IqAsyncSource::from_device_config(&DeviceConfig::RtlSdr(cfg)).await?)
        }
        #[cfg(feature = "airspy")]
        Address::Airspy { device, serial } => {
            let selector = if let Some(serial) = serial {
                desperado::airspy::DeviceSelector::Serial(crate::util::parse_airspy_serial(serial)?)
            } else {
                desperado::airspy::DeviceSelector::Index(device.unwrap_or(0))
            };
            let cfg = desperado::airspy::AirspyConfig {
                device: selector,
                center_freq,
                sample_rate,
                gain: src.gain_or(desperado::Gain::Manual(50.0)),
                bias_tee: src.bias_tee.unwrap_or(false),
                packing: false,
                lna_gain: src.lna_gain.map(|v| v as u8),
                mixer_gain: src.mixer_gain.map(|v| v as u8),
                vga_gain: src.vga_gain.map(|v| v as u8),
                gain_mode: desperado::airspy::AirspyGainMode::Sensitivity,
            };
            Ok(IqAsyncSource::from_device_config(&DeviceConfig::Airspy(cfg)).await?)
        }
        #[cfg(feature = "hackrf")]
        Address::Hackrf { device } => {
            let cfg = desperado::hackrf::HackRfConfig {
                device_index: device.unwrap_or(0),
                center_freq: center_freq as u64,
                sample_rate,
                gain: crate::util::hackrf_gain(src),
                amp_enable: src.hackrf_amp_enable(),
                bias_tee: src.bias_tee.unwrap_or(false),
            };
            Ok(IqAsyncSource::from_device_config(&DeviceConfig::HackRf(cfg)).await?)
        }
        #[cfg(feature = "soapy")]
        Address::Soapy { soapy } => {
            let cfg = desperado::soapy::SoapyConfig {
                args: soapy.clone(),
                center_freq: center_freq as f64,
                sample_rate: sample_rate as f64,
                channel: 0,
                gain: src.gain_or(desperado::Gain::Manual(49.6)),
                bias_tee: src.bias_tee.unwrap_or(false),
            };
            Ok(IqAsyncSource::from_device_config(&DeviceConfig::Soapy(cfg)).await?)
        }
        #[allow(unreachable_patterns)]
        _ => Err(anyhow::anyhow!("source type is not enabled in this build")),
    }
}

fn in_window(seconds: f64, start: Option<f64>, end: Option<f64>) -> bool {
    if let Some(s) = start {
        if seconds < s {
            return false;
        }
    }
    if let Some(e) = end {
        if seconds > e {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_is_persisted_before_a_delayed_redis_acknowledgement() {
        use tokio::io::AsyncWriteExt;
        let path =
            std::env::temp_dir().join(format!("datalink-redis-order-{}.jsonl", std::process::id()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}", listener.local_addr().unwrap());
        let published = std::sync::Arc::new(tokio::sync::Notify::new());
        let notice = published.clone();
        let (release, wait) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = tokio::io::BufReader::new(socket);
            while let Some(args) = crate::util::redis_test_support::command(&mut reader)
                .await
                .unwrap()
            {
                if args[0] == "PUBLISH" {
                    notice.notify_one();
                    wait.await.unwrap();
                    reader.get_mut().write_all(b":1\r\n").await.unwrap();
                    return;
                }
                reader.get_mut().write_all(b"+OK\r\n").await.unwrap();
            }
        });
        let mut redis = RedisPublisher::connect(&url, 0).await.unwrap();
        let output_path = path.clone();
        let emission = tokio::spawn(async move {
            let mut output = crate::util::append_jsonl(output_path.to_str().unwrap()).unwrap();
            emit_json_line(
                Some(&mut output),
                Some(&mut redis),
                "test",
                "{\"frame\":\"aa\"}",
                false,
            )
            .await
            .unwrap();
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), published.notified())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"frame\":\"aa\"}\n"
        );
        assert!(!emission.is_finished(), "publication must await Redis ACK");
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), emission)
            .await
            .unwrap()
            .unwrap();
        server.await.unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn output_record_is_visible_before_the_writer_is_dropped() {
        let path = std::env::temp_dir().join(format!(
            "datalink-vdl2-output-{}-{}.jsonl",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut writer = BufWriter::new(File::create_new(&path).unwrap());
        write_json_line(Some(&mut writer), "{\"event\":\"message\"}", false).unwrap();
        let contents_before_close = std::fs::read_to_string(&path).unwrap();
        drop(writer);
        std::fs::remove_file(path).unwrap();
        assert_eq!(contents_before_close, "{\"event\":\"message\"}\n");
    }

    #[test]
    fn verbose_mirrors_file_output_without_changing_stdout_default() {
        let path = std::env::temp_dir().join(format!(
            "datalink-vdl2-verbose-{}-{}.jsonl",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut writer = BufWriter::new(File::create_new(&path).unwrap());
        let mut stdout = Vec::new();
        write_json_line_to(Some(&mut writer), &mut stdout, "quiet", false).unwrap();
        assert!(stdout.is_empty());
        write_json_line_to(Some(&mut writer), &mut stdout, "mirrored", true).unwrap();
        assert_eq!(stdout, b"mirrored\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "quiet\nmirrored\n");
        write_json_line_to(None, &mut stdout, "default", false).unwrap();
        assert_eq!(stdout, b"mirrored\ndefault\n");
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn verbose_cli_flag_is_optional_and_accepts_short_alias() {
        #[derive(Parser)]
        struct TestArgs {
            #[command(flatten)]
            cli: Cli,
        }
        assert!(!TestArgs::try_parse_from(["vdl2"]).unwrap().cli.verbose);
        for flag in ["--verbose", "-v"] {
            let cli = TestArgs::try_parse_from(["vdl2", flag]).unwrap().cli;
            let mut options = Options::default();
            options.apply_cli_overrides(cli);
            assert!(options.verbose);
        }
    }

    fn file_source(file: &str) -> Source {
        Source {
            address: Address::File {
                file: file.to_string(),
            },
            name: None,
            center_freq: None,
            sample_rate: None,
            channels: None,
            gain: None,
            bias_tee: None,
            amp_enable: None,
            rf_gain: None,
            lna_gain: None,
            mixer_gain: None,
            vga_gain: None,
            format: None,
        }
    }

    #[test]
    fn auto_channels_include_reported_channels_and_preserve_historical_replay() {
        let src = file_source("gqrx_20260518_114025_136500000_1800000_fc.raw");
        let effective = effective_file_source(&src, None);
        let channels = effective.channels_with(auto_channels);
        for frequency in [136_300_000, 136_675_000, 136_925_000, 136_950_000] {
            assert!(channels.contains(&frequency), "missing {frequency}");
        }
        assert!(channels.windows(2).all(|pair| pair[0] < pair[1]));

        let mut narrow = src;
        narrow.center_freq = Some(136_925_000);
        narrow.sample_rate = Some(100_000);
        assert_eq!(
            auto_channels(&narrow),
            vec![136_900_000, 136_925_000, 136_950_000]
        );
        narrow.channels = Some(vec![136_975_000]);
        assert_eq!(narrow.channels_with(auto_channels), vec![136_975_000]);
    }

    #[test]
    fn fallback_scan_channels_remain_unchanged() {
        let mut src = file_source("unknown.raw");
        src.center_freq = Some(100_000_000);
        src.sample_rate = Some(100_000);
        assert_eq!(
            auto_channels(&src),
            vec![
                136_650_000,
                136_675_000,
                136_725_000,
                136_775_000,
                136_825_000,
                136_875_000,
                136_975_000,
            ]
        );
    }

    #[test]
    fn file_auto_channels_use_gqrx_inferred_sample_rate() {
        let src = file_source("gqrx_20260518_114025_136500000_1800000_fc.raw");
        let effective = effective_file_source(&src, None);
        assert_eq!(effective.center_freq_or(DEFAULT_CENTER_FREQ), 136_500_000);
        assert_eq!(effective.sample_rate(), 1_800_000);
        assert_eq!(effective.format.as_deref(), Some("cf32"));
        assert_eq!(
            effective.channels_with(auto_channels).first(),
            Some(&136_100_000)
        );
        assert_eq!(
            effective.channels_with(auto_channels).last(),
            Some(&136_975_000)
        );
    }

    #[test]
    fn wav_auto_channels_use_inferred_center_and_wav_sample_rate() {
        let src = file_source("SDRuno_20200908_152020Z_136650kHz.wav");
        let effective = effective_file_source(&src, Some(250_000));
        assert_eq!(effective.center_freq_or(DEFAULT_CENTER_FREQ), 136_650_000);
        assert_eq!(effective.sample_rate(), 250_000);
        assert_eq!(
            effective.channels_with(auto_channels),
            vec![
                136_650_000,
                136_675_000,
                136_700_000,
                136_725_000,
                136_750_000,
            ]
        );
    }
}
