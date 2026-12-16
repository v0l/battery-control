use battery_control::{Battery, Command};
use std::time::Instant;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let dir = std::env::args().nth(1).unwrap();
    unsafe {
        std::env::set_var("BATTERY_LOG_DIR", &dir);
        std::env::set_var("BATTERY_LOG", "info");
    }
    battery_control::logging::init();
    let mut pack = battery_control::demo::SimBattery::new();
    let start = Instant::now();
    let mut ticks = 0u32;
    let mut writes = 0u32;
    while start.elapsed().as_secs() < 60 {
        let _ = pack.status().await;
        ticks += 1;
        if ticks % 10 == 0 {
            let _ = pack
                .execute(Command::Toggle { id: "charging".into(), on: writes % 2 == 0 })
                .await;
            writes += 1;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    println!("ticks={ticks} writes={writes} elapsed={:?}", start.elapsed());
}