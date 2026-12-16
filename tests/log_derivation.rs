use battery_control::logging;
use std::process::Command;

fn poll_measure_bin() -> std::path::PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    let mut dir = exe.parent().map(|p| p.to_path_buf());
    for _ in 0..6 {
        if let Some(d) = &dir {
            let candidate = d.join("examples").join("poll_measure");
            if candidate.exists() {
                return candidate;
            }
        }
        dir = dir.and_then(|d| d.parent().map(|p| p.to_path_buf()));
    }
    exe
}

fn measure_app_minute(dir: &std::path::Path) -> usize {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let bin = poll_measure_bin();
    let out = Command::new(&bin)
        .arg(dir)
        .arg("30")
        .env("BATTERY_LOG_DIR", dir)
        .env("BATTERY_LOG", "info")
        .env_remove("RUST_LOG")
        .output()
        .unwrap_or_else(|e| panic!("run {}: {e}", bin.display()));
    assert!(out.status.success(), "poll_measure failed: {}", String::from_utf8_lossy(&out.stderr));
    let len = std::fs::metadata(dir.join(logging::FILE_NAME))
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    let _ = std::fs::remove_dir_all(dir);
    len
}

#[test]
fn shipped_defaults_match_a_fresh_measurement_within_its_spread() {
    let dir = std::env::temp_dir().join(format!(
        "bc-spread-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let runs: Vec<usize> = (0..4).map(|_| measure_app_minute(&dir)).collect();
    let low = *runs.iter().min().unwrap();
    let high = *runs.iter().max().unwrap();
    assert!(
        logging::measured::APP_BYTES_PER_MINUTE >= low
            && logging::measured::APP_BYTES_PER_MINUTE <= high,
        "shipped rate {} is outside the measured range {}..{} (runs {runs:?})",
        logging::measured::APP_BYTES_PER_MINUTE,
        low,
        high
    );
    let _ = std::fs::remove_dir_all(&dir);
}