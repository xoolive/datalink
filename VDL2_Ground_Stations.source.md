# VDL2 ground-station reference provenance

- File: `VDL2_Ground_Stations.txt`
- Maintainer: Sergi (acars-vdl2 community).
- Source: <https://acars-vdl2.groups.io/g/main/files/VDL2_Ground_Stations.txt>
- Baseline: November 9, 2026 revision ([#7406](https://acars-vdl2.groups.io/g/main/message/7406)), retrieved November 10 using authorized Groups.io access (SHA-256 `702cceae2696b48c570c97060488145cf62e97d6ad2117c4ebfbdec4838be2e4`).
- Local update: December 11, 2026, applying the two verbatim records announced in [#7456](https://acars-vdl2.groups.io/g/main/message/7456) (December 6) and [#7457](https://acars-vdl2.groups.io/g/main/message/7457) (December 10) to the baseline. The December file itself was not downloaded; the result is not claimed to be byte-identical to it.
- Local SHA-256: `6b860ae60c3c2ce81da8b7371c09ceb90c13d6838732348e525a1bda94c81793`
- Format: ISO-8859 text with CRLF line endings, preserved without conversion.
- Local comparison: 2,522 lines versus 2,520 in the baseline, with only the two announced records added.

## Redistribution statement

In [forum message #7402](https://acars-vdl2.groups.io/g/main/message/7402), November 5, 2026, Sergi answered a request to redistribute this file on GitHub/in release archives:

> Hello Radim, the list is publicly available and may be redistributed. If you come across any new ground station that is not included in the list, please let us know. Thank you.

This permission concerns the station list, not all forum content. No additional license terms are inferred. Keep attribution and provenance with redistributed copies.

## Changes observed in the retrieved file

The December notices add `129B7A [LATI Tirana Intl Albania 136.725] [Tirana]` and `12369A [VLE-NONE Valle 136.100] [Grand Canyon AZ]`.

The November 9 revision adds `114D5A` for KIWA Phoenix Mesa Gateway on 136.100 MHz (Mesa, Arizona), matching the announcement and the downloaded file diff.

The preceding local update (2,503 to 2,519 lines) included station identifiers for John Wayne (KSNA), Huatulco (MMBT), Rotenburg (EDXQ), Eberswalde (EDAV), Oberpfaffenhofen (EDMO), Manchester (EGCC), Cork (EICK), Zielona Gora (EPZG), Brno (LKTB), Gyor (LHPR), Pecs (LHPP), Timisoara (LRTR), Nairobi (HKJK) and Goa Manohar (VOGA). Existing Timisoara frequency and Bogota coordinate descriptions are among the corrections.

The upstream `214A28` entry labels LKTB Brno Turany as Hungary. This appears geographically inconsistent; it is preserved verbatim rather than silently corrected. Station labels and observations remain community data, not independently verified ground truth.

## Reused station codes

The #7457 notification describes **2,522 entries plus 29 duplicate-code cases, representing 2,551 ground stations**. These are the maintainer's reported counts, not independently verified unique physical sites. The local text file has 2,522 lines and no repeated first-column code; some lines instead describe multiple station identities for one code.

The author highlights reuse involving Korea and other ARINC stations sharing USA codes in the inclusive ranges `10500A`–`1050FA` and `10540A`–`1054FA`. Do not assume a station code maps to one globally unique airport or coordinate. A future lookup should preserve alternatives and use reception/location context rather than silently choosing one site. This is dataset interpretation guidance, not a decoder change.

This source is converted into the embedded `crates/datalink/data/vdl2_stations.json` lookup. The original bytes, labels, provenance and ambiguous descriptions are retained; no coordinates are guessed. Runtime binaries use the embedded JSON by default, and library callers can use `datalink::stations` without enabling the CLI. See `crates/datalink/data/README.md` for the public API and regeneration procedure.
