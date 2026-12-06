//! Miscellaneous helpers shared by frontends and merged receiver mode.
//!
//! This module contains path expansion, hexadecimal formatting, capture-parameter
//! inference from common SDR filenames, hardware gain helpers, and Redis pub/sub
//! publishing for decoded application messages.

use crate::event::ProtocolMessage;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Expand a leading `~/` path segment to the current user's home directory.
pub(crate) fn expanduser(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

/// Open JSONL output without truncating existing recordings.
///
/// Complete an unterminated last line before subsequent records. This preserves
/// every existing byte; it does not repair an already partial/corrupt JSON row.
pub(crate) fn append_jsonl(path: &str) -> std::io::Result<std::io::BufWriter<std::fs::File>> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(expanduser(path))?;
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            file.write_all(b"\n")?;
        }
    }
    Ok(std::io::BufWriter::new(file))
}

/// Format bytes as uppercase hexadecimal for JSON output.
pub(crate) fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

/// RF/I/Q parameters inferred from a capture filename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CaptureParams {
    /// Center frequency in Hz.
    pub center_freq: u32,
    /// Sample rate in samples per second, when present in the filename.
    pub sample_rate: Option<u32>,
    /// I/Q format, when the filename encodes it.
    pub format: Option<desperado::IqFormat>,
}

/// Infer capture parameters from known filename conventions.
///
/// GQRX, SDRuno and rtl_sdr names (including `.zst`) are recognised by
/// [`desperado::capture`]; any other name ending in `<digits>kHz` still
/// yields a center frequency.
pub(crate) fn infer_capture_params(path: &str) -> Option<CaptureParams> {
    desperado::capture::parse_capture_filename(path)
        .and_then(|meta| {
            Some(CaptureParams {
                center_freq: meta.center_freq_hz?,
                sample_rate: meta.sample_rate_hz,
                format: meta.format,
            })
        })
        .or_else(|| {
            infer_khz_center_freq(path).map(|center_freq| CaptureParams {
                center_freq,
                sample_rate: None,
                format: None,
            })
        })
}

fn infer_khz_center_freq(path: &str) -> Option<u32> {
    let name = Path::new(path).file_name()?.to_string_lossy();
    let lower = name.to_ascii_lowercase();
    let khz_pos = lower.rfind("khz")?;
    let prefix = &lower[..khz_pos];
    let digits_rev: String = prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits_rev.is_empty() {
        return None;
    }
    let digits: String = digits_rev.chars().rev().collect();
    digits.parse::<u32>().ok().map(|khz| khz * 1000)
}

#[cfg(feature = "hackrf")]
pub(crate) fn hackrf_gain(src: &crate::source::Source) -> desperado::Gain {
    let mut elements = Vec::new();
    if let Some(value_db) = src.lna_gain {
        elements.push(desperado::GainElement {
            name: desperado::GainElementName::Lna,
            value_db,
        });
    }
    if let Some(value_db) = src.vga_gain {
        elements.push(desperado::GainElement {
            name: desperado::GainElementName::Vga,
            value_db,
        });
    }
    if elements.is_empty() {
        src.gain_or(desperado::Gain::Manual(30.0))
    } else {
        desperado::Gain::Elements(elements)
    }
}

#[cfg(feature = "airspy")]
pub(crate) fn parse_airspy_serial(value: &str) -> anyhow::Result<u64> {
    desperado::sdr::parse_airspy_serial(value).map_err(anyhow::Error::msg)
}

/// Select the Redis pub/sub topic for a decoded protocol message.
pub(crate) fn redis_topic_for_record(record: &ProtocolMessage) -> &'static str {
    match record {
        ProtocolMessage::Avlc(frame) => match &frame.payload {
            Some(acars::decode::avlc::AvlcPayload::Acars(acars)) => acars_redis_topic(&acars.app),
            Some(acars::decode::avlc::AvlcPayload::X25(x25)) => x25_redis_topic(x25),
            Some(acars::decode::avlc::AvlcPayload::Xid(_)) => "datalink-xid",
            Some(acars::decode::avlc::AvlcPayload::Unknown(_)) => "datalink-unknown",
            None => "datalink-vdl2",
        },
        ProtocolMessage::Acars(msg) => acars_redis_topic(&msg.app),
        ProtocolMessage::Hfdl(_) => "datalink-hfdl",
        ProtocolMessage::Airframes(af) => {
            if let Some(app) = &af.app {
                acars_redis_topic(app)
            } else if af.payload.label.as_deref() == Some("SQ") {
                "datalink-sq"
            } else {
                "datalink-acars"
            }
        }
        ProtocolMessage::App(app) => acars_redis_topic(app),
    }
}

fn x25_redis_topic(x25: &acars::decode::x25::X25Packet) -> &'static str {
    use acars::decode::x25::{ClnpInner, X25Inner};

    let has_atn_cpdlc = matches!(
        x25.inner.as_ref(),
        Some(X25Inner::ClnpCompressed(clnp))
            if matches!(clnp.inner.as_ref(), Some(ClnpInner::Cotp(pdus)) if pdus.iter().any(|p| p.atn_cpdlc.is_some()))
    );

    if has_atn_cpdlc {
        "datalink-cpdlc"
    } else {
        "datalink-x25"
    }
}

fn acars_redis_topic(app: &acars::decode::payload::AcarsAppPayload) -> &'static str {
    match app {
        acars::decode::payload::AcarsAppPayload::Arinc622(arinc) => match arinc.imi {
            acars::decode::payload::arinc622::Imi::At1
            | acars::decode::payload::arinc622::Imi::Cr1
            | acars::decode::payload::arinc622::Imi::Cc1
            | acars::decode::payload::arinc622::Imi::Dr1 => "datalink-cpdlc",
            acars::decode::payload::arinc622::Imi::Ads => "datalink-adsc",
            _ => "datalink-acars",
        },
        acars::decode::payload::AcarsAppPayload::Squitter(_) => "datalink-sq",
        _ => "datalink-acars",
    }
}

/// Minimal Redis pub/sub publisher with optional retry-on-failure behaviour.
pub(crate) struct RedisPublisher {
    client: redis::Client,
    connection: redis::aio::MultiplexedConnection,
    retry_interval: Duration,
    log_prefix: &'static str,
    interrupted: bool,
}

impl RedisPublisher {
    /// Connect to Redis using the default log prefix.
    pub(crate) async fn connect(url: &str, retry_interval_secs: u64) -> anyhow::Result<Self> {
        Self::connect_with_prefix(url, retry_interval_secs, "datalink").await
    }

    /// Connect to Redis using a caller-specific log prefix.
    pub(crate) async fn connect_with_prefix(
        url: &str,
        retry_interval_secs: u64,
        log_prefix: &'static str,
    ) -> anyhow::Result<Self> {
        let client = redis::Client::open(url)?;
        let connection = client.get_multiplexed_async_connection().await?;
        Ok(Self {
            client,
            connection,
            retry_interval: Duration::from_secs(retry_interval_secs),
            log_prefix,
            interrupted: false,
        })
    }

    /// Await Redis acceptance before console output. An uncertain delivery may
    /// be replayed after reconnect; this is not deduplication/exactly-once delivery.
    /// False means retry was disabled or publication was interrupted.
    pub(crate) async fn publish(&mut self, topic: &str, payload: &str) -> bool {
        use redis::AsyncCommands;
        if self.interrupted {
            return false;
        }
        let started = std::time::Instant::now();
        let shutdown = tokio::signal::ctrl_c();
        tokio::pin!(shutdown);
        let mut reconnect = false;
        loop {
            if reconnect {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => {
                        eprintln!("{}: Redis retry interrupted; last delivery is uncertain", self.log_prefix);
                        self.interrupted = true;
                        return false;
                    },
                    _ = tokio::time::sleep(self.retry_interval) => {}
                }
                let connection = tokio::select! {
                    biased;
                    _ = &mut shutdown => { self.interrupted = true; return false; },
                    result = self.client.get_multiplexed_async_connection() => result,
                };
                match connection {
                    Ok(connection) => self.connection = connection,
                    Err(error) => {
                        eprintln!("{}: Redis reconnect failed: {error}", self.log_prefix);
                        continue;
                    }
                }
            }
            let result: redis::RedisResult<i64> = tokio::select! {
                biased;
                _ = &mut shutdown => {
                    eprintln!("{}: Redis publish interrupted; last delivery is uncertain", self.log_prefix);
                    self.interrupted = true;
                    return false;
                },
                result = self.connection.publish(topic, payload) => result,
            };
            match result {
                Ok(_) => {
                    if started.elapsed() >= Duration::from_millis(250) {
                        eprintln!(
                            "{}: Redis acknowledgement for {topic} took {:.3}s",
                            self.log_prefix,
                            started.elapsed().as_secs_f64()
                        );
                    }
                    return true;
                }
                Err(err) if self.retry_interval.is_zero() => {
                    eprintln!(
                        "{}: Redis publish to {topic} failed: {err}",
                        self.log_prefix
                    );
                    return false;
                }
                Err(err) => {
                    eprintln!("{}: Redis publish to {topic} failed: {err}; reconnecting in {}s (delivery uncertain; retry may duplicate)", self.log_prefix, self.retry_interval.as_secs());
                    reconnect = true;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod redis_test_support {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    pub async fn command(
        reader: &mut tokio::io::BufReader<tokio::net::TcpStream>,
    ) -> std::io::Result<Option<Vec<String>>> {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(None);
        }
        let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
        let mut args = Vec::new();
        for _ in 0..count {
            line.clear();
            reader.read_line(&mut line).await?;
            let len: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
            let mut bytes = vec![0; len + 2];
            reader.read_exact(&mut bytes).await?;
            args.push(String::from_utf8(bytes[..len].to_vec()).unwrap());
        }
        Ok(Some(args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn redis_reconnects_before_retrying_an_uncertain_publish() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut payloads = Vec::new();
            for attempt in 0..2 {
                let (socket, _) = listener.accept().await.unwrap();
                let mut reader = tokio::io::BufReader::new(socket);
                while let Some(args) = redis_test_support::command(&mut reader).await.unwrap() {
                    if args[0].eq_ignore_ascii_case("PUBLISH") {
                        payloads.push(args[2].clone());
                        if attempt == 1 {
                            reader.get_mut().write_all(b":1\r\n").await.unwrap();
                        }
                        break; // First connection is deliberately lost without an ACK.
                    }
                    reader.get_mut().write_all(b"+OK\r\n").await.unwrap();
                }
            }
            payloads
        });
        let mut publisher = RedisPublisher::connect(&url, 1).await.unwrap();
        let published = tokio::time::timeout(
            Duration::from_secs(4),
            publisher.publish("test", "same-frame"),
        )
        .await
        .unwrap();
        assert!(published);
        assert_eq!(server.await.unwrap(), vec!["same-frame", "same-frame"]);
    }

    #[test]
    fn jsonl_output_appends_across_runs_and_separates_existing_last_line() {
        use std::io::Write;
        for (index, prefix) in ["", "{\"old\":true}\n", "{\"old\":true}"]
            .iter()
            .enumerate()
        {
            let path = std::env::temp_dir().join(format!(
                "datalink-append-{}-{}-{index}.jsonl",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            if !prefix.is_empty() {
                std::fs::write(&path, prefix).unwrap();
            }
            for run in [1, 2] {
                let mut writer = append_jsonl(path.to_str().unwrap()).unwrap();
                writeln!(writer, "{{\"run\":{run}}}").unwrap();
                writer.flush().unwrap();
                let saved = std::fs::read_to_string(&path).unwrap();
                assert!(saved.starts_with(prefix));
                let rows: Vec<serde_json::Value> = saved
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                assert_eq!(rows.len(), run + usize::from(!prefix.is_empty()));
                assert_eq!(rows.last().unwrap()["run"], run);
            }
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn infers_gqrx_capture_params() {
        let params = infer_capture_params("gqrx_20260518_114025_136500000_1800000_fc.raw").unwrap();
        assert_eq!(params.center_freq, 136_500_000);
        assert_eq!(params.sample_rate, Some(1_800_000));
        assert_eq!(params.format, Some(desperado::IqFormat::Cf32));
    }

    #[test]
    fn infers_compressed_and_rtlsdr_capture_params() {
        let params =
            infer_capture_params("gqrx_20260603_083011_134000000_8000000_fc.raw.zst").unwrap();
        assert_eq!(params.sample_rate, Some(8_000_000));
        let params = infer_capture_params("rtlsdr_136850000_1050000_dumpvdl_6min.rtl").unwrap();
        assert_eq!(params.center_freq, 136_850_000);
        assert_eq!(params.sample_rate, Some(1_050_000));
        assert_eq!(params.format, Some(desperado::IqFormat::Cu8));
    }

    #[test]
    fn infers_sdruno_center_only() {
        let params = infer_capture_params("HFDL_10081kHz.wav").unwrap();
        assert_eq!(params.center_freq, 10_081_000);
        assert_eq!(params.sample_rate, None);
        assert_eq!(params.format, None);
    }
}
