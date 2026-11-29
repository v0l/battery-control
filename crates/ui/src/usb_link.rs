use crate::platform::{Platform, UsbDevice};
use crate::usb::chip_for;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub type Link = crate::pty::Bridge;

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub struct Link;

#[cfg(not(any(target_os = "linux", target_os = "android")))]
impl Link {
    pub fn path(&self) -> &str {
        ""
    }

    pub fn alive(&self) -> bool {
        false
    }
}

pub struct Plan {
    pub ask: Vec<String>,
    pub open: Vec<UsbDevice>,
    pub unknown: Vec<UsbDevice>,
}

pub fn plan(devices: &[UsbDevice], bridged: &[String]) -> Plan {
    let mut plan = Plan { ask: Vec::new(), open: Vec::new(), unknown: Vec::new() };
    for d in devices {
        if chip_for(d.vid, d.pid, d.cdc).is_none() {
            plan.unknown.push(d.clone());
        } else if !d.allowed {
            plan.ask.push(d.name.clone());
        } else if !bridged.contains(&d.name) {
            plan.open.push(d.clone());
        }
    }
    plan
}

pub fn label(d: &UsbDevice) -> String {
    if d.product.is_empty() {
        format!("usb {:04x}:{:04x}", d.vid, d.pid)
    } else {
        format!("usb {}", d.product)
    }
}

pub fn bridge_all(
    platform: &dyn Platform,
    bridges: &mut Vec<(String, Link)>,
    notices: &dyn Fn(String),
) -> Vec<(String, String)> {
    let devices = platform.usb_devices();
    bridges.retain(|(name, link)| link.alive() && devices.iter().any(|d| &d.name == name));
    let names: Vec<String> = bridges.iter().map(|(n, _)| n.clone()).collect();
    let plan = plan(&devices, &names);
    for name in &plan.ask {
        platform.ask_usb(name);
    }
    if !plan.ask.is_empty() {
        notices("allow the USB adapter, then scan again".into());
    }
    for d in &plan.unknown {
        log::info!("usb {:04x}:{:04x} is not a serial adapter this app drives", d.vid, d.pid);
    }
    for d in plan.open {
        match open(platform, &d) {
            Ok(link) => bridges.push((d.name.clone(), link)),
            Err(e) => notices(format!("{}: {e}", label(&d))),
        }
    }
    bridges
        .iter()
        .filter_map(|(name, link)| {
            let d = devices.iter().find(|d| &d.name == name)?;
            Some((link.path().to_string(), label(d)))
        })
        .collect()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn open(platform: &dyn Platform, d: &UsbDevice) -> std::io::Result<Link> {
    let chip = chip_for(d.vid, d.pid, d.cdc).ok_or_else(|| std::io::Error::other("not a serial adapter"))?;
    let io = platform.open_usb(&d.name)?;
    crate::pty::Bridge::open(io, chip)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn open(_platform: &dyn Platform, _d: &UsbDevice) -> std::io::Result<Link> {
    Err(std::io::Error::other("USB host serial needs Linux or Android"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, vid: u16, pid: u16, cdc: bool, allowed: bool) -> UsbDevice {
        UsbDevice { name: name.into(), vid, pid, cdc, allowed, product: String::new() }
    }

    #[test]
    fn adapters_without_permission_are_asked_and_others_skipped() {
        let devices = [
            dev("a", 0x1a86, 0x7523, false, false),
            dev("b", 0x0403, 0x6001, false, true),
            dev("c", 0x046d, 0xc52b, false, true),
            dev("d", 0x10c4, 0xea60, false, true),
        ];
        let p = plan(&devices, &["d".to_string()]);
        assert_eq!(p.ask, vec!["a".to_string()]);
        assert_eq!(p.open.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), vec!["b"]);
        assert_eq!(p.unknown.len(), 1);
    }

    #[test]
    fn labels_name_the_adapter() {
        let mut d = dev("a", 0x1a86, 0x7523, false, true);
        assert_eq!(label(&d), "usb 1a86:7523");
        d.product = "CH340 serial".into();
        assert_eq!(label(&d), "usb CH340 serial");
    }
}
