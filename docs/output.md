# Output format

`datalink` emits JSONL messages. This beta output uses a common header and sibling
protocol objects rather than the old `event` / `message` / `aircraft` envelope.
There is **no schema version field** and **no deduplication**. Existing consumers
of the older envelope need updating before using this output.

The internal Rust `DecodedEvent` and protocol representations remain separate
from this JSON projection. In particular, the new output must not be deserialized
as the legacy `DecodedEvent` envelope. This change does not update Travel or Tangram.

## Header and observations

Common fields, omitted when unavailable:

- `timestamp`: Unix seconds, with an explicit `time_source` on native IQ frames;
- `frame`: raw frame bytes, including their existing FCS where applicable, in lowercase hex;
- `bearer`: `vhf`, `vdl2`, `hfdl`, `decoded`, or `unknown`;
- `icao24`: the identified aircraft, never a ground-station/broadcast address;
- `registration`: registration from this message or upstream metadata;
- `flight_id`: the ACARS flight identifier when carried by the message, not an inferred ATC callsign;
- `station`, `direction`: normalized VDL2 addressing;
- `station_name`, `station_full_name`, `station_latitude`, `station_longitude`: structured reference enrichment;
- `kinematics`: the existing structured position/altitude/speed summary, when available;
- `metadata`: reception observations. This prototype emits one item per decoded row.

HFDL local aircraft IDs remain `aircraft_id`; they are not promoted to ICAO addresses.
Aircraft identity is absent on ground broadcasts. FCS-failed AVLC frames retain typed
raw addresses under `avlc`, but do not promote untrustworthy aircraft/station identity.
Unknown AVLC address categories are explicitly unknown, not assumed to be aircraft.

Each metadata item preserves `source_id`, `name`, `source_class`, optional `format`
and `channel_hz`. VDL2 additionally exposes measurements already calculated by the
PHY: `signal_dbfs`, `noise_dbfs` and `freq_offset_hz`. dBFS estimates are not
calibrated dBm or directly comparable to every receiver's RSSI scale. Sources
without these measurements omit them rather than inventing values.

### Live clock versus file timing

Live SDR VDL2/VHF and merged IQ frames use **`SystemTime::now()` when the
demodulator emits the frame**, with `time_source: "system"`. Neither sample count,
nominal rate nor run-start time contributes to that live timestamp. It is a host
observation time, not an RF/GNSS timestamp; queued decoding can still be delayed.
Sample rates still matter for DSP correctness even though they no longer drive
the live wall clock.

File/stdin/WAV paths retain their existing run-start-plus-samples clock, explicitly
labeled `time_source: "run_start_samples"`. This fallback is not a claim of the
original capture's UTC. The capture-origin work in PR #31 remains separate.
Re-decoding historical JSON preserves its recorded timestamps instead of replacing
them with today's system time.

No observations are combined. Identical frames and legitimate retransmissions
remain separate rows until a separately designed deduplication stage exists.

## VDL2 example

Schematic example: frame hex is abbreviated, and the station label is illustrative.
No payload fields are discarded merely to meet a nesting-depth limit.

```json
{
  "timestamp": 1794492448.215,
  "time_source": "system",
  "frame": "9460…12d",
  "bearer": "vdl2",
  "icao24": "392aed",
  "registration": "F-GKXN",
  "flight_id": "AF92PE",
  "station": "2190e1",
  "station_name": "LFPG",
  "station_full_name": "Paris Charles de Gaulle France",
  "station_latitude": 49.0,
  "station_longitude": 2.6,
  "direction": "downlink",
  "avlc": {
    "src": {"icao24": "392aed", "addr_type": "aircraft"},
    "dst": {"icao24": "2190e1", "addr_type": "ground_station"},
    "role": "Command",
    "lcf": "I",
    "ns": 4,
    "nr": 5,
    "poll": false,
    "fcs_ok": true
  },
  "acars": {
    "mode": "2", "label": "B9", "msg_nb": "J03", "sequence": "A",
    "block_id": "8", "ack": "NAK", "block_end": "ETX",
    "text": "/LFPG.TI2/000LFPGA9F82"
  },
  "atis_request": {"airport": "LFPG", "current_atis": "A", "offset": 0, "crc": "9F82"},
  "metadata": [{
    "source_id": "mini", "name": "airspy:0", "source_class": "iq",
    "channel_hz": 136850000, "signal_dbfs": -21.3,
    "noise_dbfs": -45.0, "freq_offset_hz": -120.0
  }]
}
```

For an uplink, `icao24` remains the destination aircraft, `station` is the source
ground station, and `direction` is `uplink`. Ground-to-all-stations frames use
`direction: "broadcast"` and omit aircraft identity.

### Tagged AVLC control fields

Old externally tagged form:

```json
{"lcf": {"S": {"sfunc": "ReceiveReady", "recv_seq": 5, "pf": false}}}
```

New `avlc` fields (implemented with an internally tagged output enum):

```json
{"lcf": "S", "sfunc": "ReceiveReady", "nr": 5, "poll_final": false}
```

Information frames use `lcf: "I"`, `ns`, `nr`, `poll`. Unnumbered frames use
`lcf: "U"`, `name`, `mfunc`, `poll_final`. The role is retained so the physical
P/F bit can be interpreted as Poll or Final. Typed source/destination addresses
and `fcs_ok` remain available for diagnosis and re-decoding.

### Applications and structured protocols

`avlc`, `acars`, `x25` and `xid` are sibling protocol objects when present. ACARS
applications such as `atis_request` or `arinc622` are siblings too. The ACARS
registration and flight identifier are promoted to the header, and its block ID
is a scalar string rather than a second externally tagged wrapper.

Genuine structured payloads stay structured: X.25 inner protocols, COTP message
arrays, CPDLC elements/fragments, weather bundles, ARINC 622 headers and unknown
fields are not arbitrarily flattened. Unknown AVLC payload bytes are retained as
`payload: {"type": "unknown", "frame": "..."}`. Unit/scalar application variants
use `application: {"type": "...", "data": ...}` where needed.

Other bearers use the same header/metadata projection and preserve their decoded
content under `acars`, `hfdl`, `airframes` or named application objects. This does
not imply uniform address types or new protocol support.

## Station-name enrichment

The default reference is embedded as
`crates/datalink/data/vdl2_stations.json`: 2,520 records, with source provenance and
approximate coordinates where the reference supplies an unambiguous pair. No
working-directory lookup or separate file is needed. The public library API
`datalink::stations::{lookup, default_stations, STATIONS_JSON}` is available even
without the CLI/default features. See the bundled `data/README.md` for records,
API examples and the reproducible update command.

The standalone VDL2 command can use an explicit replacement text or JSON file:

```sh
datalink vdl2 capture.raw --stations-file /path/to/VDL2_Ground_Stations.txt
```

An explicitly requested file that cannot be read is an error. Both UTF-8 and the
forum text's Latin-1 encoding are accepted. `station_name` is the short code, such
as `LFBO`; `station_full_name` omits code, coordinate and frequency tokens.
Coordinates use signed decimal degrees, with the source's coarse minute-scale
precision. Missing coordinates are omitted, not guessed. Multi-site descriptions
are flagged `station_ambiguous` and have no fabricated single location or code.
Raw station addresses remain available for re-decoding with a corrected reference.
The embedded JSON retains original labels and attribution.

## Sinks

Without `--output`, decoded events go to stdout as JSONL. For standalone VDL2,
`--output PATH` selects a file instead. File sinks append by default and create
missing files; existing recordings are not truncated. This also applies to VHF
file output and merged-mode `output.jsonl`. A missing final newline is completed
before adding records; this does not repair an already partial/corrupt JSON row.
VDL2 records are flushed immediately.
Diagnostics and `--stats` go to stderr. Add `--verbose` (`-v`) to mirror records:

```sh
datalink vdl2 'airspy://0?sample_rate=6M&center_freq=136.5M' \
  --output vdl2.jsonl --verbose
```

Publication order is **file write/flush → Redis PUBLISH acknowledgement → stdout**
when Redis is enabled. Console output therefore no longer leads successful broker
acceptance. This does not guarantee that a subscriber, staging store or UI has
already processed the record. File/stdout/Redis use the exact same serialized row.

Redis failures reconnect when retries are enabled. The currently locked Redis
client uses a 500 ms response timeout; exceeding it can trigger the configured
retry wait (5 seconds by default), rather than prove the subscriber is slow.
An acknowledgement delayed by at least 250 ms is reported on stderr. Ctrl-C can interrupt publication/reconnect
waits; an uncertain delivery may be replayed and duplicated after reconnect.
There is no deduplication or claim of exactly-once delivery. Setting
`--redis-retry-interval 0` logs failures and continues without a delivery guarantee.
A slow/unavailable broker can still hold up decoding; no background queue is
introduced to conceal that backpressure. A blocked stdout can also slow decoding
when verbose mirroring is explicitly enabled. Do not redirect/tee to the same path as `--output`, and do not use an IQ input
file as the output path. Appending the beta layout to an older recording creates
a mixed-layout file; use a fresh filename if the reader cannot accept both.
Flush is
not an `fsync` guarantee. Ctrl-C is retained during the raw/file/SDR VDL2 loop and
acted on at a chunk boundary; USB shutdown still depends on the driver. The
separate WAV loop has not gained interrupt handling here.

Merged receiver sinks use TOML:

```toml
[output]
jsonl = "datalink.jsonl" # "-" selects stdout
redis_url = "redis://localhost:6379" # optional
```

JSONL and Redis use the same projected output. Redis topic selection still uses
the decoded application: `datalink-acars`, `datalink-adsc`, `datalink-cpdlc`,
`datalink-hfdl`, `datalink-sq`, `datalink-vdl2`, `datalink-x25`, `datalink-xid`,
`datalink-unknown`.

## Beta transition

There is deliberately no version marker. Older recordings still contain their
original envelopes; the internal legacy representations have not been removed.
Readers must recognize the new protocol sibling layout instead of relying on
`message.avlc`, `aircraft.icao24` or `receiver.channel_hz`. New output cannot be
made compatible with an old strict reader merely by retaining the same topic.
Capture-origin improvements in PR #31 remain separate from the explicit live
system clock described above.
