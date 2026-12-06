#![cfg(feature = "cli")]

use datalink::acars::decode::acars::{
    AcarsMessage, AckType, BlockId, MessageDirection, ReassemblyHint,
};
use datalink::acars::decode::avlc::{
    AddrType, AvlcAddr, AvlcFrame, AvlcLcf, AvlcPayload, FrameRole, SFunc,
};
use datalink::acars::decode::payload::arinc623::atis::AtisRequest;
use datalink::acars::decode::payload::AcarsAppPayload;
use datalink::event::*;
use datalink::wire::{to_value, StationNames};
use serde_json::json;

fn frame(lcf: AvlcLcf) -> AvlcFrame {
    AvlcFrame {
        src: AvlcAddr {
            icao24: 0x392aed,
            addr_type: AddrType::Aircraft,
            status: false,
        },
        dst: AvlcAddr {
            icao24: 0x2190e1,
            addr_type: AddrType::GroundStation,
            status: false,
        },
        role: FrameRole::Command,
        ag_status: None,
        lcf,
        fcs_ok: true,
        payload: None,
    }
}

fn event(frame: AvlcFrame) -> DecodedEvent {
    DecodedEvent {
        event: "message".into(),
        timestamp: Some(1794492448.215),
        bearer: Bearer::Vdl2,
        source: SourceMetadata {
            id: "mini".into(),
            name: "airspy:0".into(),
            class: SourceClass::Iq,
            format: None,
        },
        receiver: Some(ReceiverMetadata {
            bearer: Bearer::Vdl2,
            channel_hz: Some(136_850_000),
            time_source: Some("system".into()),
            signal_dbfs: Some(-21.3),
            noise_dbfs: Some(-45.0),
            freq_offset_hz: Some(-120.0),
        }),
        aircraft: None,
        kinematics: None,
        raw_frame_hex: Some("AABB".into()),
        message: ProtocolMessage::Avlc(Box::new(frame)),
    }
}

fn stations() -> StationNames {
    StationNames::from_bytes(b"2190E1 [LFPG Paris Charles de Gaulle] [France]\r\n")
}

#[test]
fn atis_request_has_header_protocol_siblings_and_one_observation() {
    let mut f = frame(AvlcLcf::I {
        send_seq: 4,
        recv_seq: 5,
        poll: false,
    });
    f.payload = Some(AvlcPayload::Acars(Box::new(AcarsMessage {
        mode: '2',
        reg: "F-GKXN".into(),
        ack: AckType::Nak,
        label: "B9".into(),
        block_id: BlockId::Downlink(8),
        msg_nb: Some("J03".into()),
        sequence: Some('A'),
        flight_id: Some("AF92PE".into()),
        sublabel: None,
        txt: "/LFPG.TI2/000LFPGA9F82".into(),
        direction: MessageDirection::AirToGround,
        reassembly: ReassemblyHint::FinalBlock,
        app: AcarsAppPayload::AtisRequest(AtisRequest {
            airport: "LFPG".into(),
            current_atis: "A".into(),
            offset: 0,
            crc: "9F82".into(),
        }),
    })));
    let row = to_value(&event(f), &stations()).unwrap();
    assert_eq!(row["icao24"], "392aed");
    assert_eq!(row["registration"], "F-GKXN");
    assert_eq!(row["flight_id"], "AF92PE");
    assert_eq!(row["station"], "2190e1");
    assert_eq!(row["station_name"], "LFPG");
    assert_eq!(row["station_full_name"], "Paris Charles de Gaulle");
    assert_eq!(row["time_source"], "system");
    assert_eq!(row["direction"], "downlink");
    assert_eq!(row["frame"], "aabb");
    assert_eq!(row["avlc"]["lcf"], "I");
    assert_eq!(row["avlc"]["ns"], 4);
    assert_eq!(row["avlc"]["nr"], 5);
    assert_eq!(row["avlc"]["fcs_ok"], true);
    assert_eq!(row["acars"]["text"], "/LFPG.TI2/000LFPGA9F82");
    assert_eq!(row["atis_request"]["airport"], "LFPG");
    assert_eq!(row["atis_request"]["offset"], 0);
    assert_eq!(row["metadata"].as_array().unwrap().len(), 1);
    assert_eq!(row["metadata"][0]["channel_hz"], 136_850_000);
    assert_eq!(row["metadata"][0]["freq_offset_hz"], -120.0);
    assert!(row["metadata"][0]["signal_dbfs"].as_f64().is_some());
    for removed in [
        "event",
        "message",
        "aircraft",
        "source",
        "receiver",
        "v",
        "schema_version",
    ] {
        assert!(row.get(removed).is_none(), "unexpected {removed}");
    }
    assert!(row["avlc"].get("payload").is_none());
    assert!(row["acars"].get("app").is_none());
}

#[test]
fn supervisory_and_unnumbered_controls_are_tagged_beside_their_fields() {
    let s = to_value(
        &event(frame(AvlcLcf::S {
            sfunc: SFunc::ReceiveReady,
            recv_seq: 5,
            pf: true,
        })),
        &stations(),
    )
    .unwrap();
    assert_eq!(s["avlc"]["lcf"], "S");
    assert_eq!(s["avlc"]["sfunc"], "ReceiveReady");
    assert_eq!(s["avlc"]["nr"], 5);
    assert_eq!(s["avlc"]["poll_final"], true);
    assert!(s["avlc"].get("S").is_none());
    let u = to_value(
        &event(frame(AvlcLcf::U {
            name: "XID".into(),
            mfunc: 0x2b,
            pf: false,
        })),
        &stations(),
    )
    .unwrap();
    assert_eq!(u["avlc"]["lcf"], "U");
    assert_eq!(u["avlc"]["mfunc"], 0x2b);
}

#[test]
fn uplink_keeps_the_aircraft_as_icao24_not_the_ground_station() {
    let mut f = frame(AvlcLcf::I {
        send_seq: 0,
        recv_seq: 0,
        poll: false,
    });
    std::mem::swap(&mut f.src, &mut f.dst);
    let row = to_value(&event(f), &stations()).unwrap();
    assert_eq!(row["icao24"], "392aed");
    assert_eq!(row["station"], "2190e1");
    assert_eq!(row["direction"], "uplink");
    assert_eq!(row["avlc"]["src"]["addr_type"], "ground_station");
}

#[test]
fn ground_broadcast_and_unknown_types_do_not_invent_aircraft_identity() {
    let mut f = frame(AvlcLcf::U {
        name: "XID".into(),
        mfunc: 0x2b,
        pf: false,
    });
    f.src = f.dst.clone();
    f.dst = AvlcAddr {
        icao24: 0xffffff,
        addr_type: AddrType::AllStations,
        status: false,
    };
    let row = to_value(&event(f.clone()), &stations()).unwrap();
    assert!(row.get("icao24").is_none());
    assert_eq!(row["station"], "2190e1");
    assert_eq!(row["direction"], "broadcast");
    f.dst.addr_type = AddrType::Unknown;
    assert!(to_value(&event(f), &stations())
        .unwrap()
        .get("icao24")
        .is_none());
}

#[test]
fn failed_fcs_is_explicit_and_does_not_promote_untrusted_identity() {
    let mut f = frame(AvlcLcf::I {
        send_seq: 0,
        recv_seq: 0,
        poll: false,
    });
    f.fcs_ok = false;
    let mut e = event(f);
    e.aircraft = Some(Aircraft {
        icao24: Some("badbad".into()),
        registration: None,
        aircraft_id: None,
    });
    let row = to_value(&e, &stations()).unwrap();
    assert_eq!(row["avlc"]["fcs_ok"], false);
    assert!(row.get("icao24").is_none());
    assert!(row.get("station_name").is_none());
    assert_eq!(row["avlc"]["src"]["icao24"], "392aed");
}

#[test]
fn station_names_can_be_replaced_and_support_latin1_without_altering_addresses() {
    let names =
        StationNames::from_bytes(b"2190e1 [New label \xe9] [France]\r\nnot-an-address [Bad]\n");
    let f = frame(AvlcLcf::I {
        send_seq: 0,
        recv_seq: 0,
        poll: false,
    });
    let row = to_value(&event(f.clone()), &names).unwrap();
    assert_eq!(row["station_full_name"], "New label é");
    assert!(row.get("station_name").is_none());
    assert_eq!(row["station"], "2190e1");
    let unknown = to_value(&event(f), &StationNames::default()).unwrap();
    assert!(unknown.get("station_name").is_none());
    assert_eq!(unknown["station"], "2190e1");
}

#[test]
fn unknown_payload_and_missing_absolute_time_survive_projection() {
    let mut f = frame(AvlcLcf::I {
        send_seq: 0,
        recv_seq: 0,
        poll: false,
    });
    f.payload = Some(AvlcPayload::Unknown(vec![0xde, 0xad]));
    let mut e = event(f);
    e.timestamp = None;
    let row = to_value(&e, &stations()).unwrap();
    assert!(row.get("timestamp").is_none());
    assert_eq!(row["payload"], json!({"type":"unknown", "frame":"dead"}));
    // The internal protocol API remains serializable in its previous representation.
    assert!(serde_json::to_value(&e).unwrap().get("message").is_some());
}
