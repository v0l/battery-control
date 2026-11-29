use std::io;
use std::time::Duration;

pub const REQ_OUT_VENDOR: u8 = 0x40;
pub const REQ_IN_VENDOR: u8 = 0xC0;
pub const REQ_OUT_CLASS_INTERFACE: u8 = 0x21;
pub const REQ_OUT_VENDOR_INTERFACE: u8 = 0x41;
pub const CONTROL_TIMEOUT: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbChip {
    CdcAcm,
    Ftdi,
    Ch340,
    Cp210x,
}

impl UsbChip {
    pub fn name(self) -> &'static str {
        match self {
            UsbChip::CdcAcm => "CDC ACM",
            UsbChip::Ftdi => "FTDI",
            UsbChip::Ch340 => "CH340",
            UsbChip::Cp210x => "CP210x",
        }
    }
}

const FTDI: &[u16] = &[0x6001, 0x6006, 0x6010, 0x6011, 0x6014, 0x6015];
const CH340: &[u16] = &[0x5523, 0x7522, 0x7523, 0x55D4];
const CP210X: &[u16] = &[0xEA60, 0xEA61, 0xEA63, 0xEA70, 0xEA71, 0xEA80];

pub fn chip_for(vid: u16, pid: u16, has_cdc_data: bool) -> Option<UsbChip> {
    match vid {
        0x0403 if FTDI.contains(&pid) => Some(UsbChip::Ftdi),
        0x1A86 if CH340.contains(&pid) => Some(UsbChip::Ch340),
        0x10C4 if CP210X.contains(&pid) => Some(UsbChip::Cp210x),
        _ if has_cdc_data => Some(UsbChip::CdcAcm),
        _ => None,
    }
}

pub enum BulkIn {
    Bytes(usize),
    Gone,
}

pub trait UsbIo: Send {
    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
        timeout: Duration,
    ) -> io::Result<()>;
    fn control_in(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        len: usize,
        timeout: Duration,
    ) -> io::Result<Vec<u8>>;
    fn bulk_out(&mut self, data: &[u8], timeout: Duration) -> io::Result<()>;
    fn bulk_in(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<BulkIn>;
    fn interface(&self) -> u16;
    fn max_packet(&self) -> usize;
    fn close(&mut self);
}

pub fn ftdi_divisor(baud: u32) -> u32 {
    const FRAC: [u32; 8] = [0, 3, 2, 4, 1, 5, 6, 7];
    let baud = baud.max(1);
    let eighths = (48_000_000 + baud) / (2 * baud);
    let divisor = (eighths >> 3) | (FRAC[(eighths & 7) as usize] << 14);
    match divisor {
        1 => 0,
        0x4001 => 1,
        d => d,
    }
}

pub fn ch340_divisor(baud: u32) -> u16 {
    const CLOCK: u32 = 48_000_000;
    let clk_div = |ps: u32, fact: u32| 1u32 << (12 - 3 * ps - fact);
    let speed = baud.clamp(46, 1_500_000);
    let ps = (0..=3u32)
        .rev()
        .find(|&ps| speed > CLOCK / (clk_div(ps, 1) * 512))
        .unwrap_or(0);
    let mut fact = 1;
    let mut cd = clk_div(ps, fact);
    let mut div = CLOCK / (cd * speed);
    if !(9..=255).contains(&div) {
        div /= 2;
        cd *= 2;
        fact = 0;
    }
    let div = div.max(2);
    let up = 16 * CLOCK / (cd * div) - 16 * speed;
    let down = 16 * speed - 16 * CLOCK / (cd * (div + 1));
    let mut div = if up >= down { div + 1 } else { div };
    if fact == 1 && div % 2 == 0 {
        div /= 2;
        fact = 0;
    }
    (((0x100 - div) << 8) | (fact << 2) | ps) as u16
}

pub fn configure(io: &mut dyn UsbIo, chip: UsbChip, baud: u32) -> io::Result<()> {
    let t = CONTROL_TIMEOUT;
    let iface = io.interface();
    match chip {
        UsbChip::CdcAcm => {
            let mut coding = baud.to_le_bytes().to_vec();
            coding.extend_from_slice(&[0, 0, 8]);
            io.control_out(REQ_OUT_CLASS_INTERFACE, 0x20, 0, iface, &coding, t)?;
            io.control_out(REQ_OUT_CLASS_INTERFACE, 0x22, 0x0003, iface, &[], t)?;
        }
        UsbChip::Ftdi => {
            let d = ftdi_divisor(baud);
            io.control_out(REQ_OUT_VENDOR, 0x00, 0, 0, &[], t)?;
            io.control_out(REQ_OUT_VENDOR, 0x01, 0x0303, 0, &[], t)?;
            io.control_out(REQ_OUT_VENDOR, 0x02, 0, 0, &[], t)?;
            io.control_out(REQ_OUT_VENDOR, 0x03, (d & 0xFFFF) as u16, (d >> 16) as u16, &[], t)?;
            io.control_out(REQ_OUT_VENDOR, 0x04, 0x0008, 0, &[], t)?;
            io.control_out(REQ_OUT_VENDOR, 0x09, 2, 0, &[], t)?;
        }
        UsbChip::Ch340 => {
            let version = io
                .control_in(REQ_IN_VENDOR, 0x5F, 0, 0, 2, t)?
                .first()
                .copied()
                .unwrap_or(0);
            io.control_out(REQ_OUT_VENDOR, 0xA1, 0, 0, &[], t)?;
            let mut d = ch340_divisor(baud);
            if version > 0x27 {
                d |= 0x80;
            }
            io.control_out(REQ_OUT_VENDOR, 0x9A, 0x1312, d, &[], t)?;
            if version >= 0x30 {
                io.control_out(REQ_OUT_VENDOR, 0x9A, 0x2518, 0x00C3, &[], t)?;
            }
            io.control_out(REQ_OUT_VENDOR, 0xA4, !0x0060u16, 0, &[], t)?;
        }
        UsbChip::Cp210x => {
            io.control_out(REQ_OUT_VENDOR_INTERFACE, 0x00, 0x0001, iface, &[], t)?;
            io.control_out(REQ_OUT_VENDOR_INTERFACE, 0x1E, 0, iface, &baud.to_le_bytes(), t)?;
            io.control_out(REQ_OUT_VENDOR_INTERFACE, 0x03, 0x0800, iface, &[], t)?;
            io.control_out(REQ_OUT_VENDOR_INTERFACE, 0x07, 0x0303, iface, &[], t)?;
        }
    }
    Ok(())
}

pub fn payload(chip: UsbChip, stride: usize, raw: &[u8], out: &mut Vec<u8>) {
    if chip == UsbChip::Ftdi {
        for packet in raw.chunks(stride.max(3)) {
            if packet.len() > 2 {
                out.extend_from_slice(&packet[2..]);
            }
        }
    } else {
        out.extend_from_slice(raw);
    }
}

pub fn release(io: &mut dyn UsbIo, chip: UsbChip) {
    if chip == UsbChip::Cp210x {
        let iface = io.interface();
        let _ = io.control_out(REQ_OUT_VENDOR_INTERFACE, 0x00, 0, iface, &[], CONTROL_TIMEOUT);
    }
    io.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ftdi_divisors_match_the_known_table() {
        assert_eq!(ftdi_divisor(9600), 0x4138);
        assert_eq!(ftdi_divisor(38400), 0xC04E);
        assert_eq!(ftdi_divisor(115200), 0x001A);
        assert_eq!(ftdi_divisor(3_000_000), 0);
        assert_eq!(ftdi_divisor(2_000_000), 1);
    }

    #[test]
    fn ch340_divisors_match_the_old_factor_table() {
        assert_eq!(ch340_divisor(38400), 0x6403);
        assert_eq!(ch340_divisor(115200), 0xCC03);
        assert_eq!(ch340_divisor(9600), 0xB202);
    }

    #[test]
    fn chips_are_found_by_id_and_cdc_is_the_fallback() {
        assert_eq!(chip_for(0x0403, 0x6001, false), Some(UsbChip::Ftdi));
        assert_eq!(chip_for(0x1A86, 0x7523, false), Some(UsbChip::Ch340));
        assert_eq!(chip_for(0x10C4, 0xEA60, false), Some(UsbChip::Cp210x));
        assert_eq!(chip_for(0x04D8, 0x000A, true), Some(UsbChip::CdcAcm));
        assert_eq!(chip_for(0x1234, 0x5678, false), None);
    }

    #[test]
    fn ftdi_status_bytes_are_stripped_from_every_packet() {
        let raw = [0x01, 0x60, b'a', b'b', 0x01, 0x60, b'c'];
        let mut out = Vec::new();
        payload(UsbChip::Ftdi, 4, &raw, &mut out);
        assert_eq!(out, b"abc");
        out.clear();
        payload(UsbChip::Ch340, 4, &raw, &mut out);
        assert_eq!(out.len(), raw.len());
    }
}
