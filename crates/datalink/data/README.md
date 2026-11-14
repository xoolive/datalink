# VDL2 ground-station reference

`vdl2_stations.json` is a UTF-8, pretty-printed, address-sorted library data asset.
It is embedded at compile time, so installed binaries and library users do not
need the original text file or a particular working directory.

```json
{
  "source": {"maintainer": "Sergi / acars-vdl2 community", "sha256": "…"},
  "stations": {
    "2a3261": {
      "short_name": "LFBO",
      "full_name": "Toulouse Blagnac France",
      "latitude": 43.6,
      "longitude": 1.4,
      "label": "LFBO Toulouse Blagnac France 43°36'N 001°24'E",
      "location": "Toulouse Blagnac"
    }
  }
}
```

The bundled source contains 2,520 records. 1,103 have a direct, unambiguous
coordinate pair; 29 multi-site descriptions are marked `ambiguous`. Absent values
are omitted. No coordinates are geocoded, guessed, or copied between station
addresses. Source coordinates have minute-scale precision and are approximate;
these are station positions, never aircraft positions. Unsupported short-name
forms and ambiguous multi-site codes are not invented.

`label` retains the original first bracket for future corrections. `location` is
the original second bracket. Short names are the four-character source station
codes. Full names omit the short code, coordinate tokens and MHz channel tokens;
country/status details from the source remain intact.

The `source` object records the URL, maintainer, original file SHA-256 and the
maintainer's redistribution permission (forum message #7402, November 5, 2026).
This is community reference data, not an independently verified site database.

## Library API (including without default features)

```rust
let station = datalink::stations::lookup("2A3261").unwrap();
assert_eq!(station.short_name.as_deref(), Some("LFBO"));
assert_eq!(station.latitude, Some(43.6));

let database = datalink::stations::default_stations();
let same = database.get_by_address(0x2a3261).unwrap();
assert_eq!(same.full_name, station.full_name);
for (address, record) in database.iter() {
    // address: six lowercase hex digits; record: typed public Station fields.
    let _ = (address, record);
}

let json: &str = datalink::stations::STATIONS_JSON;
assert!(json.contains("\"stations\""));
```

This API does not enable the CLI, Tokio, USB backends or live reception when the
crate is used with `default-features = false`. JSON support was already a
transitive dependency of the decoding library; it is now explicitly available
for the station API.

## Reproducible update

Run from the repository root after obtaining an authorized replacement source:

```sh
hash=$(shasum -a 256 VDL2_Ground_Stations.txt | awk '{print $1}')
cargo run -p datalink --example update_stations -- \
  VDL2_Ground_Stations.txt "$hash" > /tmp/vdl2_stations.json
# Inspect the generated diff and tests before replacing the bundled asset.
cp /tmp/vdl2_stations.json crates/datalink/data/vdl2_stations.json
```

The same parser handles UTF-8 and the forum text file's Latin-1 encoding. Explicit
`--stations-file PATH` overrides can be source text or this JSON structure; no
runtime lookup file is required by default. Keep attribution and provenance with
redistributed copies.
