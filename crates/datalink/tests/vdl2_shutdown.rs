#![cfg(all(feature = "cli", unix))]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[test]
fn one_interrupt_stops_a_busy_file_decoder() {
    let path = std::env::temp_dir().join(format!(
        "datalink-vdl2-shutdown-{}-{}.cf32",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let file = std::fs::File::create_new(&path).unwrap();
    // Sparse synthetic IQ: enough work to stay busy without private captures or USB.
    file.set_len(64 * 1024 * 1024).unwrap();
    drop(file);
    let mut child = Command::new(env!("CARGO_BIN_EXE_datalink"))
        .arg("vdl2")
        .arg(&path)
        .args([
            "--format",
            "cf32",
            "--sample-rate",
            "6M",
            "--center-freq",
            "136.5M",
            "--stats",
            "--channel",
            "136.675M",
            "136.725M",
            "136.775M",
            "136.825M",
            "136.850M",
            "136.875M",
            "136.900M",
            "136.975M",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "decoder finished before signal"
    );
    assert!(Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap()
        .success());
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut timed_out = false;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(!timed_out, "decoder ignored one SIGINT while busy");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("vdl2 stats:"));
}
