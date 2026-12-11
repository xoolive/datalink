//! These tests deliberately require neither the CLI feature nor SDR backends.
use datalink::stations::{default_stations, lookup, StationNames, STATIONS_JSON};

#[test]
fn public_station_json_and_lookup_are_available_without_cli() {
    let json: serde_json::Value = serde_json::from_str(STATIONS_JSON).unwrap();
    assert_eq!(json["source"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        json["stations"].as_object().unwrap().len(),
        default_stations().len()
    );
    let record = lookup("2A3261").unwrap();
    assert_eq!(record.short_name.as_deref(), Some("LFBO"));
    assert_eq!(record.full_name, "Toulouse Blagnac France");
    assert_eq!(record.latitude, Some(43.6));
    assert_eq!(record.longitude, Some(1.4));
    assert!(default_stations().get_by_address(0x1000000).is_none());
    assert!(default_stations()
        .iter()
        .map(|(address, _)| address)
        .is_sorted());
}

#[test]
fn december_station_notices_are_in_the_embedded_lookup() {
    let valle = lookup("12369A").unwrap();
    assert_eq!(valle.label, "VLE-NONE Valle 136.100");
    assert_eq!(valle.latitude, None);

    let tirana = lookup("129B7A").unwrap();
    assert_eq!(tirana.short_name.as_deref(), Some("LATI"));
    assert_eq!(tirana.label, "LATI Tirana Intl Albania 136.725");
    assert_eq!(tirana.longitude, None);
}

#[test]
fn embedded_records_round_trip_as_a_clean_json_map() {
    let original = default_stations();
    let json = serde_json::to_vec(original).unwrap();
    let restored = StationNames::from_json(&json).unwrap();
    assert_eq!(original.len(), restored.len());
    for (address, station) in original.iter() {
        assert_eq!(
            serde_json::to_value(station).unwrap(),
            serde_json::to_value(restored.get(address).unwrap()).unwrap()
        );
        if station.ambiguous {
            assert!(station.latitude.is_none() && station.longitude.is_none());
        }
    }
}
