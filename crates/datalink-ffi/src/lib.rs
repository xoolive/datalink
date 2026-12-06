//! Swift bindings (UniFFI) for datalink's decoding, without any I/O: the
//! application keeps the connections (websocket, files) and hands each
//! message over. Results are the JSON that the `datalink` CLI writes, one
//! event per call, so that readers of its output read these unchanged.

use acars::decode::acars::{parse_acars_frame, MessageDirection};
use acars::decode::payload::arinc622;
use datalink::event::{AirframesPayload, SourceClass, SourceMetadata};
use serde::Serialize;

uniffi::setup_scaffolding!();

#[cfg(feature = "sdr")]
pub mod receiver;

const MAX_INPUT_LENGTH: usize = 256 * 1024;

/// Why a call failed.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum DatalinkError {
    /// The input is empty, too long, or not what was expected.
    #[error("{0}")]
    Input(String),
    /// The decoder did not make sense of it.
    #[error("{0}")]
    Decode(String),
    /// A decoder failed unexpectedly (a panic, caught).
    #[error("internal error: {0}")]
    Internal(String),
}

/// The library version, as the `datalink` CLI reports it.
#[uniffi::export]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// One Airframes.io event (`event` is the Socket.IO event name, usually
/// `message`; `payload_json` its JSON object) as the JSON line `datalink
/// airframes.io` writes: ACARS and ARINC 622 (ADS-C, CPDLC) decoded,
/// addresses and kinematics normalised. `source_name` names the source in
/// the output metadata (`airframes.io` by default).
#[uniffi::export]
pub fn airframes_event(
    event: String,
    payload_json: String,
    source_name: Option<String>,
) -> Result<String, DatalinkError> {
    let payload_json = checked(&payload_json, "Airframes payload")?.to_string();
    guarded(move || {
        let payload: AirframesPayload = serde_json::from_str(&payload_json)
            .map_err(|error| DatalinkError::Input(format!("invalid Airframes payload: {error}")))?;
        let source = SourceMetadata {
            id: "airframes".to_string(),
            name: source_name.unwrap_or_else(|| "airframes.io".to_string()),
            class: SourceClass::Events,
            format: Some("airframes.io".to_string()),
        };
        let decoded = datalink::normalize::normalize_airframes(source, &event, payload);
        datalink::wire::to_json(&decoded, None)
            .map_err(|error| DatalinkError::Internal(format!("serialisation failed: {error}")))
    })
}

/// A hex-encoded binary ACARS frame, decoded with its application payload,
/// as JSON. `direction`: `uplink`, `downlink` or `unknown`.
#[uniffi::export]
pub fn decode_acars(frame_hex: String, direction: String) -> Result<String, DatalinkError> {
    let frame_hex = checked(&frame_hex, "ACARS frame hex")?.to_string();
    let direction = parse_direction(&direction)?;
    guarded(move || {
        let bytes = hex::decode(&frame_hex)
            .map_err(|error| DatalinkError::Input(format!("invalid ACARS frame hex: {error}")))?;
        let message = parse_acars_frame(&bytes, direction)
            .map_err(|error| DatalinkError::Decode(format!("ACARS decode failed: {error}")))?;
        to_json(&message)
    })
}

/// An ARINC 622 application text (ADS-C, FANS-1/A CPDLC), decoded, as JSON.
/// `direction`: `uplink`, `downlink` or `unknown`.
#[uniffi::export]
pub fn decode_arinc622(text: String, direction: String) -> Result<String, DatalinkError> {
    let text = checked(&text, "ARINC 622 text")?.to_string();
    let direction = parse_direction(&direction)?;
    guarded(move || {
        let message = arinc622::parse_with_direction(&text, direction)
            .map_err(|error| DatalinkError::Decode(format!("ARINC 622 decode failed: {error}")))?;
        to_json(&message)
    })
}

/// Runs a decoder, turning a panic into an error: a malformed message must
/// not bring the application down.
fn guarded<T>(
    f: impl FnOnce() -> Result<T, DatalinkError> + std::panic::UnwindSafe,
) -> Result<T, DatalinkError> {
    std::panic::catch_unwind(f).unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_string());
        Err(DatalinkError::Internal(message))
    })
}

fn to_json<T: Serialize>(value: &T) -> Result<String, DatalinkError> {
    serde_json::to_string(value)
        .map_err(|error| DatalinkError::Internal(format!("serialisation failed: {error}")))
}

fn checked<'a>(input: &'a str, label: &str) -> Result<&'a str, DatalinkError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(DatalinkError::Input(format!("{label} must not be empty")));
    }
    if input.len() > MAX_INPUT_LENGTH {
        return Err(DatalinkError::Input(format!(
            "{label} exceeds {MAX_INPUT_LENGTH} bytes"
        )));
    }
    Ok(input)
}

fn parse_direction(value: &str) -> Result<MessageDirection, DatalinkError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "uplink" | "ground-to-air" | "ground_to_air" => Ok(MessageDirection::GroundToAir),
        "downlink" | "air-to-ground" | "air_to_ground" => Ok(MessageDirection::AirToGround),
        "unknown" | "" => Ok(MessageDirection::Unknown),
        other => Err(DatalinkError::Input(format!(
            "invalid direction {other:?}; expected uplink, downlink or unknown"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airframes_row_becomes_a_cli_line() {
        let row = r#"{"label":"16","text":"POSA1N50474E  6299,MAT-03 ,204526,349,BOMBI  ,205855,,-55, 37, 806,817","from_hex":"408143","to_hex":"10930A","source_type":"vdl2","timestamp":1795207629.842354,"frequency":136.975,"id":"8181554978","airframe_id":682664,"tail":"G-DHMD","airframe":{"icao":"408143","tail":"G-DHMD"},"flight":{"latitude":50.519792,"longitude":6.026372,"altitude":35000.0,"track":106.55}}"#;
        let line = airframes_event("message".into(), row.into(), None).unwrap();
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(line.contains("408143"), "{line}");
        assert!(value.is_object());
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(matches!(
            airframes_event("message".into(), "".into(), None),
            Err(DatalinkError::Input(_))
        ));
        assert!(matches!(
            airframes_event("message".into(), "[1,".into(), None),
            Err(DatalinkError::Input(_))
        ));
        assert!(matches!(
            decode_acars("zz".into(), "uplink".into()),
            Err(DatalinkError::Input(_))
        ));
    }
}
