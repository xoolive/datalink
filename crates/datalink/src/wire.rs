//! Beta JSON output projection, separate from protocol/parser representations.
//!
//! No version field or reception deduplication is applied. Internal DecodedEvent
//! serialization remains available to library users; CLI consumers must use the
//! projected layout rather than deserialize it as the legacy envelope.

use acars::decode::acars::AcarsMessage;
use acars::decode::avlc::{AvlcLcf, AvlcPayload, SFunc};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::event::{DecodedEvent, ProtocolMessage};

pub use crate::stations::{default_stations, StationNames};

/// A discriminator beside fields, not an externally tagged `{ "I": { ... } }`.
#[derive(Serialize)]
#[serde(tag = "lcf")]
enum Control<'a> {
    I {
        ns: u8,
        nr: u8,
        poll: bool,
    },
    S {
        sfunc: &'a SFunc,
        nr: u8,
        poll_final: bool,
    },
    U {
        name: &'a str,
        mfunc: u8,
        poll_final: bool,
    },
}

impl<'a> From<&'a AvlcLcf> for Control<'a> {
    fn from(value: &'a AvlcLcf) -> Self {
        match value {
            AvlcLcf::I {
                send_seq,
                recv_seq,
                poll,
            } => Self::I {
                ns: *send_seq,
                nr: *recv_seq,
                poll: *poll,
            },
            AvlcLcf::S {
                sfunc,
                recv_seq,
                pf,
            } => Self::S {
                sfunc,
                nr: *recv_seq,
                poll_final: *pf,
            },
            AvlcLcf::U { name, mfunc, pf } => Self::U {
                name,
                mfunc: *mfunc,
                poll_final: *pf,
            },
        }
    }
}

fn object<T: Serialize>(value: &T) -> serde_json::Result<Map<String, Value>> {
    let Value::Object(map) = serde_json::to_value(value)? else {
        unreachable!("object projection")
    };
    Ok(map)
}

fn text(out: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
        out.insert(key.into(), value.into());
    }
}

fn application(
    out: &mut Map<String, Value>,
    app: &acars::decode::payload::AcarsAppPayload,
) -> serde_json::Result<()> {
    match serde_json::to_value(app)? {
        Value::Object(map) => {
            // Named application objects are peers of the bearer protocol layers.
            // Their meaningful structured/nested content is retained unchanged.
            for (name, value) in map {
                if value.is_object() {
                    out.insert(name, value);
                } else {
                    out.insert(
                        "application".into(),
                        serde_json::json!({"type": name, "data": value}),
                    );
                }
            }
        }
        Value::String(name) if name != "none" => {
            out.insert("application".into(), serde_json::json!({"type": name}));
        }
        _ => {}
    }
    Ok(())
}

fn acars(out: &mut Map<String, Value>, message: &AcarsMessage) -> serde_json::Result<()> {
    let mut fields = object(message)?;
    fields.remove("app");
    fields.remove("tail");
    fields.remove("flight_id");
    fields.remove("direction");
    let block_id = match message.block_id {
        acars::decode::acars::BlockId::Downlink(id) => id.to_string(),
        acars::decode::acars::BlockId::Uplink(id) => id.to_string(),
    };
    fields.insert("block_id".into(), block_id.into());
    text(out, "registration", Some(&message.reg));
    text(out, "flight_id", message.flight_id.as_deref());
    out.insert("acars".into(), fields.into());
    application(out, &message.app)
}

/// Emit common identity/frame/timing fields, protocol siblings, and observations.
pub fn to_value(event: &DecodedEvent, stations: &StationNames) -> serde_json::Result<Value> {
    let mut out = Map::new();
    out.insert("bearer".into(), serde_json::to_value(event.bearer)?);
    if let Some(timestamp) = event.timestamp {
        out.insert("timestamp".into(), timestamp.into());
    }
    if let Some(frame) = &event.raw_frame_hex {
        out.insert("frame".into(), frame.trim().to_ascii_lowercase().into());
    }
    let trustworthy = !matches!(&event.message, ProtocolMessage::Avlc(frame) if !frame.fcs_ok);
    if trustworthy {
        if let Some(aircraft) = &event.aircraft {
            text(&mut out, "icao24", aircraft.icao24.as_deref());
            text(&mut out, "registration", aircraft.registration.as_deref());
            if let Some(id) = aircraft.aircraft_id {
                out.insert("aircraft_id".into(), id.into());
            }
        }
        if let Some(kinematics) = &event.kinematics {
            out.insert("kinematics".into(), serde_json::to_value(kinematics)?);
        }
    }
    match &event.message {
        ProtocolMessage::Avlc(frame) => {
            let mut fields = object(frame)?;
            fields.remove("payload");
            fields.remove("lcf");
            fields.extend(object(&Control::from(&frame.lcf))?);
            fields.insert("fcs_ok".into(), frame.fcs_ok.into());
            out.insert("avlc".into(), fields.into());
            // Aircraft identity is link-role based, never a ground/broadcast ID.
            out.remove("icao24");
            if frame.fcs_ok {
                let aircraft = if frame.src.is_aircraft() {
                    Some(&frame.src)
                } else if frame.dst.is_aircraft() {
                    Some(&frame.dst)
                } else {
                    None
                };
                if let Some(address) = aircraft.filter(|a| a.icao24 != 0 && a.icao24 != 0xffffff) {
                    out.insert("icao24".into(), format!("{:06x}", address.icao24).into());
                }
                let station = if frame.src.is_ground() {
                    Some(&frame.src)
                } else if frame.dst.is_ground() {
                    Some(&frame.dst)
                } else {
                    None
                };
                if let Some(address) = station {
                    let address = format!("{:06x}", address.icao24);
                    if let Some(station) = stations.get(&address) {
                        text(&mut out, "station_name", station.short_name.as_deref());
                        text(&mut out, "station_full_name", Some(&station.full_name));
                        if let (Some(latitude), Some(longitude)) =
                            (station.latitude, station.longitude)
                        {
                            out.insert("station_latitude".into(), latitude.into());
                            out.insert("station_longitude".into(), longitude.into());
                        }
                        if station.ambiguous {
                            out.insert("station_ambiguous".into(), true.into());
                        }
                    }
                    out.insert("station".into(), address.into());
                }
                let direction = if frame.src.is_aircraft() && frame.dst.is_ground() {
                    "downlink"
                } else if frame.src.is_ground() && frame.dst.is_aircraft() {
                    "uplink"
                } else if frame.dst.addr_type == acars::decode::avlc::AddrType::AllStations {
                    "broadcast"
                } else {
                    "unknown"
                };
                out.insert("direction".into(), direction.into());
            }
            if let Some(payload) = frame.payload.as_ref().filter(|_| frame.fcs_ok) {
                match payload {
                    AvlcPayload::Acars(message) => acars(&mut out, message)?,
                    AvlcPayload::X25(packet) => {
                        out.insert("x25".into(), serde_json::to_value(packet)?);
                    }
                    AvlcPayload::Xid(message) => {
                        out.insert("xid".into(), serde_json::to_value(message)?);
                    }
                    AvlcPayload::Unknown(bytes) => {
                        out.insert(
                            "payload".into(),
                            serde_json::json!({"type":"unknown", "frame":hex::encode(bytes)}),
                        );
                    }
                }
            }
        }
        ProtocolMessage::Acars(message) => {
            let direction = match message.direction {
                acars::decode::acars::MessageDirection::AirToGround => "downlink",
                acars::decode::acars::MessageDirection::GroundToAir => "uplink",
                acars::decode::acars::MessageDirection::Unknown => "unknown",
            };
            out.insert("direction".into(), direction.into());
            acars(&mut out, message)?;
        }
        ProtocolMessage::Hfdl(message) => {
            out.insert("hfdl".into(), serde_json::to_value(message)?);
        }
        ProtocolMessage::Airframes(message) => {
            out.insert("airframes".into(), serde_json::to_value(message)?);
        }
        ProtocolMessage::App(app) => application(&mut out, app)?,
    }
    let mut observation = object(&event.source)?;
    if let Some(id) = observation.remove("id") {
        observation.insert("source_id".into(), id);
    }
    if let Some(class) = observation.remove("class") {
        observation.insert("source_class".into(), class);
    }
    if let Some(receiver) = &event.receiver {
        let mut fields = object(receiver)?;
        fields.remove("bearer");
        if let Some(time_source) = fields.remove("time_source") {
            out.insert("time_source".into(), time_source);
        }
        observation.extend(fields);
    }
    out.insert("metadata".into(), Value::Array(vec![observation.into()]));
    Ok(out.into())
}

pub fn to_json(
    event: &DecodedEvent,
    stations: Option<&StationNames>,
) -> serde_json::Result<String> {
    serde_json::to_string(&to_value(
        event,
        stations.unwrap_or_else(|| default_stations()),
    )?)
}
