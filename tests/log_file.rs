//! The rotating file log and the control record, proven end to end: init the
//! log in a sandbox directory, drive a simulated device through a control
//! write, and read the record back from the file.

use battery_control::{Battery, Command};
use std::io::Write;

fn sandbox(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bc-logtest-{}-{}",
        tag,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(feature = "file-log")]
#[test]
fn a_control_write_lands_in_the_log_with_its_confirmation() {
    let dir = sandbox("control");
    unsafe {
        std::env::set_var("BATTERY_LOG_DIR", &dir);
        std::env::set_var("BATTERY_LOG", "info");
    }
    let path = battery_control::logging::init().expect("the file log installs");
    assert_eq!(path, dir.join("battery-control.log"));

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut pack = battery_control::demo::SimBattery::new();
        pack.execute(Command::Toggle { id: "charging".into(), on: false })
            .await
            .unwrap();
        pack.execute(Command::Set { id: "charge_limit".into(), value: "80".into() })
            .await
            .unwrap();
        let bad = pack
            .execute(Command::Toggle { id: "nope".into(), on: true })
            .await
            .unwrap_err();
        assert!(matches!(bad, battery_control::Error::Unsupported));
    });

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("control: device=DEMO-0001 cmd=toggle charging off allowed_by=TOGGLE_CHARGE reply=acknowledged"),
        "the acknowledged write must be in the log:\n{text}"
    );
    assert!(
        text.contains("control: device=DEMO-0001 cmd=set charge_limit=80 allowed_by=SET_CHARGE_LIMIT reply=acknowledged"),
        "the acknowledged set must be in the log:\n{text}"
    );
    assert!(
        text.contains("control: device=DEMO-0001 cmd=toggle nope on allowed_by=port controllability is per-port reply=failed"),
        "the refused write must be in the log with its failure:\n{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "file-log")]
#[test]
fn rotation_keeps_a_bounded_set_of_files() {
    let dir = sandbox("rotate");
    let file = dir.join(battery_control::logging::FILE_NAME);
    let rotate = file_rotate::FileRotate::new(
        file.clone(),
        file_rotate::suffix::AppendCount::new(battery_control::logging::ROTATIONS),
        file_rotate::ContentLimit::Bytes(battery_control::logging::FILE_BYTES),
        file_rotate::compression::Compression::OnRotate(1),
        None,
    );
    let mut writer = std::io::BufWriter::new(rotate);
    for i in 0..200_000u32 {
        writeln!(writer, "[2026-12-16T00:00:00Z INFO  battery_control::logging] control: device=DEMO-0001 cmd=toggle charging off allowed_by=TOGGLE_CHARGE reply=acknowledged line={i}").unwrap();
        if i % 1000 == 0 {
            writer.flush().unwrap();
        }
    }
    writer.flush().unwrap();
    drop(writer);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    files.sort();
    assert!(
        files.len() <= battery_control::logging::ROTATIONS + 1,
        "rotation must keep at most {} files, found {files:?}",
        battery_control::logging::ROTATIONS + 1
    );
    assert!(files.iter().any(|f| f == "battery-control.log"), "the live file must exist");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(feature = "file-log"))]
#[test]
fn file_log_disabled_builds_still_compile() {}