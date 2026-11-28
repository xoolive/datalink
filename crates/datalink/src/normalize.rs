//! Decoding without I/O: Airframes.io rows into decoded events, and the
//! aircraft summary of any protocol message. Used by the CLI and by
//! bindings (no tokio, no websocket).

use acars::decode::acars::{decode_acars_text_payload, MessageDirection};
use acars::decode::payload::AcarsAppPayload;

use crate::event::{
    Aircraft, AirframesAddr, AirframesAddrType, AirframesMessage, AirframesPayload, DecodedEvent,
    ProtocolMessage, ReceiverMetadata, SourceMetadata,
};

/// Extract a compact aircraft identity summary from any protocol message.
pub fn aircraft_summary(msg: &ProtocolMessage) -> Option<Aircraft> {
    match msg {
        ProtocolMessage::Avlc(frame) => {
            let icao24 = if frame.src.is_aircraft() {
                Some(format!("{:06x}", frame.src.icao24))
            } else if frame.dst.is_aircraft() {
                Some(format!("{:06x}", frame.dst.icao24))
            } else {
                None
            };
            let registration =
                if let Some(acars::decode::avlc::AvlcPayload::Acars(msg)) = &frame.payload {
                    Some(msg.reg.clone())
                } else {
                    None
                };
            if icao24.is_some() || registration.is_some() {
                Some(Aircraft {
                    icao24,
                    aircraft_id: None,
                    registration,
                })
            } else {
                None
            }
        }
        ProtocolMessage::Acars(msg) => Some(Aircraft {
            icao24: None,
            aircraft_id: None,
            registration: Some(msg.reg.clone()),
        }),
        ProtocolMessage::Hfdl(hf) => {
            if let acars::decode::hfdl::HfdlPdu::Mpdu(acars::decode::hfdl::Mpdu::Downlink(dl)) =
                &hf.pdu
            {
                Some(Aircraft {
                    icao24: None,
                    aircraft_id: Some(dl.src_aircraft_id as u64),
                    registration: None,
                })
            } else {
                None
            }
        }
        ProtocolMessage::Airframes(af) => {
            // TODO avoid allocating new strings
            let icao24 = extract_airframes_aircraft(af);
            let registration = extract_airframes_registration(&af.payload);
            let aircraft_id = af.payload.airframe_id.filter(|id| *id != 0);
            if icao24.is_some() || registration.is_some() || aircraft_id.is_some() {
                Some(Aircraft {
                    icao24,
                    aircraft_id,
                    registration,
                })
            } else {
                None
            }
        }
        ProtocolMessage::App(app) => match &**app {
            acars::decode::payload::AcarsAppPayload::Arinc622(msg) => Some(Aircraft {
                icao24: None,
                aircraft_id: None,
                registration: Some(msg.registration.clone()),
            }),
            _ => None,
        },
    }
}

/// Convert one upstream Airframes event payload into the common decoded-event envelope.
pub fn normalize_airframes(
    source: SourceMetadata,
    event: &str,
    payload: AirframesPayload,
) -> DecodedEvent {
    let bearer = payload.source_type;

    let app = if event == "message" {
        payload.text.as_deref().map(|text| {
            let normalized_text = normalize_arinc622_text(text).unwrap_or_else(|| text.to_string());
            let direction = infer_airframes_direction(
                payload.label.as_deref().unwrap_or(""),
                payload.link_direction.as_deref(),
            );
            decode_acars_text_payload(
                payload.label.as_deref().unwrap_or(""),
                None,
                &normalized_text,
                direction,
            )
        })
    } else {
        None
    };

    let timestamp = payload.timestamp.or(payload.created_at);
    let raw_kinematics = payload.kinematics();
    let app_kinematics = app.as_ref().and_then(|app| {
        use acars::decode::compact::ExtractKinematics;
        app.kinematics()
    });
    let kinematics = match (raw_kinematics, app_kinematics) {
        (Some(raw), Some(app)) => Some(raw.merge(app)),
        (Some(raw), None) => Some(raw),
        (None, Some(app)) => Some(app),
        (None, None) => None,
    };
    let (src, dst) = normalize_airframes_addrs(&payload, app.as_ref());
    let af_msg = AirframesMessage {
        payload,
        src,
        dst,
        app,
    };
    let pmsg = ProtocolMessage::Airframes(Box::new(af_msg));

    DecodedEvent {
        event: "message".to_string(),
        timestamp,
        bearer,
        source,
        receiver: None::<ReceiverMetadata>,
        aircraft: aircraft_summary(&pmsg),
        kinematics,
        raw_frame_hex: None,
        message: pmsg,
    }
}

fn normalize_airframes_addrs(
    payload: &AirframesPayload,
    app: Option<&AcarsAppPayload>,
) -> (Option<AirframesAddr>, Option<AirframesAddr>) {
    let from = payload.from_hex.as_deref().and_then(normalize_hex_addr);
    let to = payload.to_hex.as_deref().and_then(normalize_hex_addr);
    let aircraft_icao = payload
        .airframe
        .as_ref()
        .and_then(|a| a.icao.as_deref())
        .and_then(normalize_hex_addr);
    let is_squitter =
        matches!(app, Some(AcarsAppPayload::Squitter(_))) || payload.label.as_deref() == Some("SQ");

    let mut src_type = AirframesAddrType::Unknown;
    let mut dst_type = AirframesAddrType::Unknown;

    if is_squitter {
        if from.is_some() {
            src_type = AirframesAddrType::GroundStation;
        }
    } else if let Some(aircraft_icao) = aircraft_icao.as_deref() {
        if from.as_deref() == Some(aircraft_icao) {
            src_type = AirframesAddrType::Aircraft;
            if to.is_some() {
                dst_type = AirframesAddrType::GroundStation;
            }
        } else if to.as_deref() == Some(aircraft_icao) {
            dst_type = AirframesAddrType::Aircraft;
            if from.is_some() {
                src_type = AirframesAddrType::GroundStation;
            }
        }
    }

    if src_type == AirframesAddrType::Unknown && dst_type == AirframesAddrType::Unknown {
        match payload.link_direction.as_deref() {
            Some("downlink") => {
                if from.is_some() {
                    src_type = AirframesAddrType::Aircraft;
                }
                if to.is_some() {
                    dst_type = AirframesAddrType::GroundStation;
                }
            }
            Some("uplink") => {
                if from.is_some() {
                    src_type = AirframesAddrType::GroundStation;
                }
                if to.is_some() {
                    dst_type = AirframesAddrType::Aircraft;
                }
            }
            _ => {}
        }
    }

    (
        from.map(|icao24| AirframesAddr {
            icao24,
            addr_type: src_type,
        }),
        to.map(|icao24| AirframesAddr {
            icao24,
            addr_type: dst_type,
        }),
    )
}

fn normalize_hex_addr(value: &str) -> Option<String> {
    let value = value
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    (value.len() == 6 && value.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

/// Extract the best available aircraft ICAO24 address from an Airframes message.
pub fn extract_airframes_aircraft(msg: &AirframesMessage) -> Option<String> {
    msg.payload
        .airframe
        .as_ref()
        .and_then(|a| a.icao.as_deref())
        .and_then(normalize_hex_addr)
        .or_else(|| {
            msg.src
                .as_ref()
                .into_iter()
                .chain(msg.dst.as_ref())
                .find(|addr| addr.addr_type == AirframesAddrType::Aircraft)
                .map(|addr| addr.icao24.clone())
        })
}

/// Extract the best available aircraft registration from an Airframes row.
pub fn extract_airframes_registration(row: &AirframesPayload) -> Option<String> {
    row.tail
        .as_deref()
        .or_else(|| row.airframe.as_ref().and_then(|a| a.tail.as_deref()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn normalize_arinc622_text(text: &str) -> Option<String> {
    if text.starts_with('/') {
        return has_arinc622_imi(text).then(|| text.to_string());
    }
    for token in text.split_whitespace().rev() {
        if has_arinc622_imi(token) {
            return Some(format!("/{token}"));
        }
    }
    None
}

fn has_arinc622_imi(text: &str) -> bool {
    [".AT1.", ".CR1.", ".CC1.", ".DR1.", ".ADS."]
        .iter()
        .any(|needle| text.contains(needle))
}

fn infer_airframes_direction(label: &str, link_direction: Option<&str>) -> MessageDirection {
    match label {
        "AA" => MessageDirection::GroundToAir,
        "BA" => MessageDirection::AirToGround,
        _ => match link_direction {
            Some("uplink") => MessageDirection::GroundToAir,
            Some("downlink") => MessageDirection::AirToGround,
            _ => MessageDirection::Unknown,
        },
    }
}
