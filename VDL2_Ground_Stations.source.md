# VDL2 ground-station reference provenance

- File: `VDL2_Ground_Stations.txt`
- Maintainer: Sergi (acars-vdl2 community).
- Source: <https://acars-vdl2.groups.io/g/main/files/VDL2_Ground_Stations.txt>
- Retrieved: November 10, 2026, using authorized Groups.io access.
- Announced revision: November 9, 2026, [forum message #7406](https://acars-vdl2.groups.io/g/main/message/7406).
- SHA-256: `702cceae2696b48c570c97060488145cf62e97d6ad2117c4ebfbdec4838be2e4`
- Format: upstream ISO-8859 text with CRLF line endings, preserved without conversion.
- Local comparison: 2,520 lines versus 2,519 in the previous local copy; exactly one added record, `114D5A [KIWA Phoenix Mesa Gateway 136.100] [Mesa AZ]`. No other upstream content changes.

## Redistribution statement

In [forum message #7402](https://acars-vdl2.groups.io/g/main/message/7402), November 5, 2026, Sergi answered a request to redistribute this file on GitHub/in release archives:

> Hello Radim, the list is publicly available and may be redistributed. If you come across any new ground station that is not included in the list, please let us know. Thank you.

This permission concerns the station list, not all forum content. No additional license terms are inferred. Keep attribution and provenance with redistributed copies.

## Changes observed in the retrieved file

The November 9 revision adds `114D5A` for KIWA Phoenix Mesa Gateway on 136.100 MHz (Mesa, Arizona), matching the announcement and the downloaded file diff.

The preceding local update (2,503 to 2,519 lines) included station identifiers for John Wayne (KSNA), Huatulco (MMBT), Rotenburg (EDXQ), Eberswalde (EDAV), Oberpfaffenhofen (EDMO), Manchester (EGCC), Cork (EICK), Zielona Gora (EPZG), Brno (LKTB), Gyor (LHPR), Pecs (LHPP), Timisoara (LRTR), Nairobi (HKJK) and Goa Manohar (VOGA). Existing Timisoara frequency and Bogota coordinate descriptions are among the corrections.

The upstream `214A28` entry labels LKTB Brno Turany as Hungary. This appears geographically inconsistent; it is preserved verbatim rather than silently corrected. Station labels and observations remain community data, not independently verified ground truth.

## Reused station codes

The #7406 notification describes **2,520 entries plus 29 duplicate-code cases, representing 2,549 ground stations**. These are the maintainer's reported counts, not independently verified unique physical sites. The text file has 2,520 lines and no repeated first-column code; some lines instead describe multiple station identities for one code.

The author highlights reuse involving Korea and other ARINC stations sharing USA codes in the inclusive ranges `10500A`–`1050FA` and `10540A`–`1054FA`. Do not assume a station code maps to one globally unique airport or coordinate. A future lookup should preserve alternatives and use reception/location context rather than silently choosing one site. This is dataset interpretation guidance, not a decoder change.

This source is converted into the embedded `crates/datalink/data/vdl2_stations.json` lookup. The original bytes, labels, provenance and ambiguous descriptions are retained; no coordinates are guessed. Runtime binaries use the embedded JSON by default, and library callers can use `datalink::stations` without enabling the CLI. See `crates/datalink/data/README.md` for the public API and regeneration procedure.
