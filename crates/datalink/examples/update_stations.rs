//! Regenerate the embedded reference; see data/README.md for usage/provenance.
use serde::Serialize;
use std::{env, fs};

#[derive(Serialize)]
struct Source<'a> {
    reference_file: &'a str,
    url: &'a str,
    maintainer: &'a str,
    sha256: &'a str,
    redistribution: &'a str,
}

#[derive(Serialize)]
struct Database<'a> {
    source: Source<'a>,
    stations: datalink::stations::StationNames,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let path = args.next().ok_or("expected station text path")?;
    let sha256 = args.next().ok_or("expected source SHA-256")?;
    let stations = datalink::stations::StationNames::from_bytes(&fs::read(&path)?);
    if stations.is_empty() {
        return Err("station source contains no records".into());
    }
    let database = Database {
        source: Source {
            reference_file: "VDL2_Ground_Stations.txt",
            url: "https://acars-vdl2.groups.io/g/main/files/VDL2_Ground_Stations.txt",
            maintainer: "Sergi / acars-vdl2 community",
            sha256: &sha256,
            redistribution: "Permitted by maintainer in forum message #7402, November 5, 2026",
        },
        stations,
    };
    println!("{}", serde_json::to_string_pretty(&database)?);
    Ok(())
}
