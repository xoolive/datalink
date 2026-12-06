//! Embedded, replaceable VDL2 ground-station reference metadata.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::OnceLock};

/// Pretty-printed, embedded reference JSON with source provenance and records.
/// Available to library users even with `default-features = false`.
pub const STATIONS_JSON: &str = include_str!("../data/vdl2_stations.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Station {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    pub full_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    /// Original first bracket, retained for provenance and future corrections.
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ambiguous: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StationNames(BTreeMap<String, Station>);

impl StationNames {
    pub fn load(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
            Self::from_json(&bytes)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
        } else {
            Ok(Self::from_bytes(&bytes))
        }
    }

    pub fn from_json(bytes: &[u8]) -> serde_json::Result<Self> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
        let entries = if let Some(entries) = value.get_mut("stations") {
            entries.take()
        } else {
            value
        };
        let result: Self = serde_json::from_value(entries)?;
        for (address, station) in &result.0 {
            if address.len() != 6
                || !address.bytes().all(|b| b.is_ascii_hexdigit())
                || station.latitude.is_some() != station.longitude.is_some()
                || station
                    .latitude
                    .is_some_and(|v| !v.is_finite() || v.abs() > 90.0)
                || station
                    .longitude
                    .is_some_and(|v| !v.is_finite() || v.abs() > 180.0)
            {
                return Err(<serde_json::Error as serde::de::Error>::custom(
                    "invalid station address or coordinates",
                ));
            }
        }
        Ok(Self(
            result
                .0
                .into_iter()
                .map(|(key, value)| (key.to_ascii_lowercase(), value))
                .collect(),
        ))
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        let text = std::str::from_utf8(bytes)
            .map(str::to_owned)
            .unwrap_or_else(|_| bytes.iter().map(|&b| char::from(b)).collect());
        let mut stations = BTreeMap::new();
        for line in text.lines() {
            let Some((address, rest)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            if address.len() != 6 || !address.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let Some((label, tail)) = rest
                .trim_start()
                .strip_prefix('[')
                .and_then(|v| v.split_once(']'))
            else {
                continue;
            };
            let label = label.trim();
            if label.is_empty() {
                continue;
            }
            let location = tail
                .trim_start()
                .strip_prefix('[')
                .and_then(|v| v.split_once(']'))
                .map(|(v, _)| v.trim().to_owned())
                .filter(|v| !v.is_empty());
            stations.insert(address.to_ascii_lowercase(), parse_station(label, location));
        }
        Self(stations)
    }

    /// Lookup a six-digit hexadecimal ground-station address, case-insensitively.
    pub fn get(&self, address: &str) -> Option<&Station> {
        self.0.get(&address.to_ascii_lowercase())
    }
    pub fn get_by_address(&self, address: u32) -> Option<&Station> {
        if address > 0xffffff {
            return None;
        }
        self.get(&format!("{address:06x}"))
    }
    /// Iterate the station records in stable address order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Station)> {
        self.0
            .iter()
            .map(|(address, station)| (address.as_str(), station))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn coordinate(token: &str, latitude: bool) -> Option<f64> {
    let token = token.trim_matches(|c: char| matches!(c, ',' | '(' | ')'));
    let (body, sign) = match token.as_bytes().last()? {
        b'N' if latitude => (&token[..token.len() - 1], 1.0),
        b'S' if latitude => (&token[..token.len() - 1], -1.0),
        b'E' if !latitude => (&token[..token.len() - 1], 1.0),
        b'W' if !latitude => (&token[..token.len() - 1], -1.0),
        _ => return None,
    };
    let (degrees, minutes) = body.split_once('°').or_else(|| body.split_once('º'))?;
    let degrees: f64 = degrees.parse().ok()?;
    let minutes: f64 = minutes.trim_end_matches(['\'', '’']).parse().ok()?;
    let value = degrees + minutes / 60.0;
    if degrees < 0.0
        || !(0.0..60.0).contains(&minutes)
        || !value.is_finite()
        || value > if latitude { 90.0 } else { 180.0 }
    {
        return None;
    }
    Some(sign * value)
}

fn parse_station(label: &str, location: Option<String>) -> Station {
    let tokens: Vec<_> = label.split_whitespace().collect();
    // A reused address describing multiple sites must not acquire one guessed location.
    let ambiguous = label.contains(" / ");
    let short_name = tokens
        .first()
        .filter(|token| {
            !ambiguous
                && token.len() == 4
                && token
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        })
        .map(|token| (*token).to_owned());
    let latitude = (!ambiguous)
        .then(|| tokens.iter().find_map(|v| coordinate(v, true)))
        .flatten();
    let longitude = (!ambiguous)
        .then(|| tokens.iter().find_map(|v| coordinate(v, false)))
        .flatten();
    let have_pair = latitude.is_some() && longitude.is_some();
    let name: Vec<_> = tokens
        .iter()
        .enumerate()
        .filter_map(|(index, token)| {
            let frequency = token.contains('.')
                && token
                    .parse::<f64>()
                    .ok()
                    .is_some_and(|v| (100.0..200.0).contains(&v));
            if (index == 0 && short_name.is_some())
                || coordinate(token, true).is_some()
                || coordinate(token, false).is_some()
                || frequency
            {
                None
            } else {
                Some(*token)
            }
        })
        .collect();
    let full_name = if name.is_empty() {
        label.to_owned()
    } else {
        name.join(" ")
    };
    Station {
        short_name,
        full_name,
        latitude: if have_pair { latitude } else { None },
        longitude: if have_pair { longitude } else { None },
        label: label.into(),
        location,
        ambiguous,
    }
}

pub fn default_stations() -> &'static StationNames {
    static STATIONS: OnceLock<StationNames> = OnceLock::new();
    STATIONS.get_or_init(|| {
        StationNames::from_json(STATIONS_JSON.as_bytes())
            .expect("embedded station data must be valid")
    })
}

/// Lookup in the built-in table without accessing the filesystem.
pub fn lookup(address: &str) -> Option<&'static Station> {
    default_stations().get(address)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_names_coordinates_and_hemispheres_without_frequency_text() {
        let db = StationNames::from_bytes("2a3261 [LFBO Toulouse Blagnac France 43°36'N 001°24'E 136.825] [Toulouse Blagnac]\n123456 [TEST Southern Site 12°30'S 077°12'W] [Test]".as_bytes());
        let station = db.get("2a3261").unwrap();
        assert_eq!(station.short_name.as_deref(), Some("LFBO"));
        assert_eq!(station.full_name, "Toulouse Blagnac France");
        assert_eq!(station.latitude, Some(43.6));
        assert_eq!(station.longitude, Some(1.4));
        let south = db.get("123456").unwrap();
        assert_eq!(south.latitude, Some(-12.5));
        assert_eq!(south.longitude, Some(-77.2));
    }
    #[test]
    fn ambiguity_and_missing_coordinates_are_not_guessed() {
        let db = StationNames::from_bytes("123456 [KAAA Site One 40°30'N 070°30'W / EBBB Site Two] [Two sites]\nabcdef [LFPG Paris France] [Paris]".as_bytes());
        assert!(db.get("123456").unwrap().ambiguous);
        assert!(db.get("123456").unwrap().latitude.is_none());
        assert!(db.get("123456").unwrap().short_name.is_none());
        assert!(db.get("abcdef").unwrap().longitude.is_none());
        assert!(coordinate("91°00'N", true).is_none());
        assert!(coordinate("43°60'N", true).is_none());
    }
    #[test]
    fn embedded_reference_is_available_without_a_working_directory_file() {
        let db = default_stations();
        assert!(db.len() > 2000);
        assert_eq!(
            db.get("2a3261").unwrap().short_name.as_deref(),
            Some("LFBO")
        );
    }
}
