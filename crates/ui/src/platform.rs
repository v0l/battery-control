use crate::usb::UsbIo;
use std::io;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Radio {
    Ready,
    Asking,
    Off,
    Denied,
    Blocked,
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Desktop,
    Android,
    Ios,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbDevice {
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub cdc: bool,
    pub allowed: bool,
    pub product: String,
}

pub trait Platform: Send + Sync {
    fn os(&self) -> Os {
        Os::Desktop
    }

    fn serial(&self) -> bool {
        self.usb_host() || self.system_serial()
    }

    fn bluetooth(&self) -> Radio {
        Radio::Ready
    }

    fn ask_bluetooth(&self) {}

    fn open_settings(&self) {}

    fn usb_host(&self) -> bool {
        false
    }

    fn system_serial(&self) -> bool {
        true
    }

    fn usb_devices(&self) -> Vec<UsbDevice> {
        Vec::new()
    }

    fn ask_usb(&self, _name: &str) {}

    fn open_usb(&self, name: &str) -> io::Result<Box<dyn UsbIo>> {
        Err(io::Error::other(format!("no USB host here to open {name}")))
    }

    fn insets(&self) -> [f32; 4] {
        [0.0; 4]
    }

    fn leave(&self) {}

    fn thread_start(&self) {}

    fn data_dir(&self) -> PathBuf {
        desktop_dir()
    }
}

pub struct Desktop;

impl Platform for Desktop {}

fn desktop_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BATTERY_CONTROL_STATE_DIR") {
        return PathBuf::from(dir);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir)
        .join("battery_control")
}

pub fn parse_usb_devices(text: &str) -> Vec<UsbDevice> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let name = f.next()?.to_string();
            let vid = u16::from_str_radix(f.next()?, 16).ok()?;
            let pid = u16::from_str_radix(f.next()?, 16).ok()?;
            let cdc = f.next()? == "1";
            let allowed = f.next()? == "1";
            let product = f.next().unwrap_or("").trim().to_string();
            Some(UsbDevice { name, vid, pid, cdc, allowed, product })
        })
        .collect()
}

pub fn parse_radio(code: &str) -> Radio {
    match code {
        "ready" => Radio::Ready,
        "off" => Radio::Off,
        "denied" => Radio::Denied,
        "blocked" => Radio::Blocked,
        _ => Radio::Missing,
    }
}

pub fn ios_radio(authorization: isize, state: isize) -> Radio {
    match authorization {
        0 => return Radio::Asking,
        1 | 2 => return Radio::Blocked,
        _ => {}
    }
    match state {
        2 => Radio::Missing,
        3 => Radio::Blocked,
        4 => Radio::Off,
        5 => Radio::Ready,
        _ => Radio::Asking,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_bluetooth_states_map_to_the_radio_card() {
        assert_eq!(ios_radio(0, 0), Radio::Asking);
        assert_eq!(ios_radio(2, 5), Radio::Blocked);
        assert_eq!(ios_radio(1, 5), Radio::Blocked);
        assert_eq!(ios_radio(3, -1), Radio::Asking);
        assert_eq!(ios_radio(3, 1), Radio::Asking);
        assert_eq!(ios_radio(3, 2), Radio::Missing);
        assert_eq!(ios_radio(3, 4), Radio::Off);
        assert_eq!(ios_radio(3, 5), Radio::Ready);
    }

    #[test]
    fn usb_listing_from_the_activity_is_parsed() {
        let text = "/dev/bus/usb/001/002\t1a86\t7523\t0\t1\tUSB Serial\n\
                    /dev/bus/usb/001/003\t0483\t5740\t1\t0\t\n\
                    broken line\n";
        let list = parse_usb_devices(text);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].vid, 0x1a86);
        assert_eq!(list[0].pid, 0x7523);
        assert!(list[0].allowed && !list[0].cdc);
        assert_eq!(list[0].product, "USB Serial");
        assert!(list[1].cdc && !list[1].allowed);
    }

    #[test]
    fn unknown_radio_codes_mean_no_bluetooth() {
        assert_eq!(parse_radio("ready"), Radio::Ready);
        assert_eq!(parse_radio("blocked"), Radio::Blocked);
        assert_eq!(parse_radio(""), Radio::Missing);
    }
}
