//! Finding the radio's USB serial port. The (tr)uSDX uses a WCH CH340 USB-serial chip (USB vendor 0x1A86).
//! On macOS Apple's built-in driver names it /dev/cu.usbserial-NNN; WCH's own driver names it
//! /dev/cu.wchusbserialNNN and is a frequent source of trouble, so its presence is reported.

/// One serial port as the system lists it: path and USB vendor/product id, if it is a USB device.
#[derive(Clone,Debug,PartialEq)]
pub struct Port { pub name:String, pub usb:Option<(u16,u16)>, pub serial:Option<String> }

pub const WCH_VENDOR:u16=0x1A86;
/// CH340/CH341 and the CH9102/CH343 family that some later boards use.
pub const WCH_PRODUCTS:[u16;5]=[0x7523,0x5523,0x7522,0x55D4,0x55D3];

pub fn is_ch340(p:&Port)->bool { p.usb.is_some_and(|(v,pid)|v==WCH_VENDOR && WCH_PRODUCTS.contains(&pid)) }
/// True when WCH's own macOS driver is serving a port.
pub fn wch_driver_in_use(ports:&[Port])->bool { ports.iter().any(|p|p.name.contains("wchusbserial")) }
pub const WCH_DRIVER_WARNING:&str="The WCH vendor driver is installed (port named wchusbserial). It is a known cause of dropped CAT and audio; \
remove it and use Apple's built-in driver (port named usbserial).";

/// Choose the radio's port: the CH340 device, preferring macOS call-out devices (cu.*) over dial-in (tty.*),
/// and Apple's driver over WCH's. Errors if there is none, or more than one distinct radio.
pub fn pick(ports:&[Port])->Result<String,String> {
    let mut found:Vec<&Port>=ports.iter().filter(|p|is_ch340(p)).collect();
    if found.is_empty() {
        // Only ports with no USB vendor information fall back to the CH340's names: an FTDI or other adapter is
        // also named usbserial on macOS, and opening one asserts DTR, which can key whatever it is wired to.
        found=ports.iter().filter(|p|p.usb.is_none() && p.name.contains("usbserial")).collect();
    }
    let rank=|p:&Port|(u8::from(!p.name.contains("/cu.")),u8::from(p.name.contains("wchusbserial")),p.name.clone());
    found.sort_by_key(|p|rank(p));
    // Each radio appears as cu.X and tty.X (and maybe under both drivers): count distinct suffixes.
    let id=|p:&Port|p.name.rsplit('/').next().unwrap_or("").trim_start_matches("cu.").trim_start_matches("tty.")
        .replace("wchusbserial","").replace("usbserial-","").replace("usbserial","");
    let mut ids:Vec<String>=found.iter().map(|p|id(p)).collect(); ids.sort(); ids.dedup();
    match (found.first(),ids.len()) {
        (None,_)=>Err("no (tr)uSDX found: no CH340 USB serial port. Check the USB cable (a charge-only cable shows nothing) and that the radio is on.".into()),
        (Some(p),1)=>Ok(p.name.clone()),
        (Some(_),_)=>Err(format!("more than one CH340 serial port ({}); choose the radio's port in Settings",found.iter().map(|p|p.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// After a reconnection, the radio found at first: the same USB serial number if it has one, otherwise the same
/// port name. Never a different device, which `pick` might choose if the radio is still unplugged.
pub fn find_again(ports:&[Port],first:&Port)->Option<String> {
    let same=|p:&&Port| match &first.serial {
        Some(sn)=>p.serial.as_ref()==Some(sn) && p.usb==first.usb,
        None=>p.name==first.name && p.usb==first.usb,
    };
    let mut c:Vec<&Port>=ports.iter().filter(same).collect();
    c.sort_by_key(|p|(u8::from(!p.name.contains("/cu.")),p.name.clone()));
    c.first().map(|p|p.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(n:&str,usb:Option<(u16,u16)>)->Port { Port{name:n.into(),usb,serial:None} }
    #[test] fn never_picks_another_vendors_usbserial() {
        assert!(pick(&[p("/dev/cu.usbserial-A10K",Some((0x0403,0x6001)))]).is_err(),"FTDI cable");
    }
    #[test] fn reconnects_only_to_the_same_radio() {
        let first=Port{name:"/dev/cu.usbserial-110".into(),usb:Some((0x1A86,0x7523)),serial:None};
        assert_eq!(find_again(&[p("/dev/cu.usbserial-110",Some((0x1A86,0x7523)))],&first).as_deref(),Some("/dev/cu.usbserial-110"));
        assert_eq!(find_again(&[p("/dev/cu.usbserial-410",Some((0x1A86,0x7523)))],&first),None,"another CH340 is not the radio");
        assert_eq!(find_again(&[p("/dev/cu.usbserial-110",Some((0x0403,0x6001)))],&first),None,"another device in the same socket");
        let sn=Port{serial:Some("ABC".into()),..first.clone()};
        let moved=Port{name:"/dev/cu.usbserial-410".into(),usb:Some((0x1A86,0x7523)),serial:Some("ABC".into())};
        assert_eq!(find_again(&[moved],&sn).as_deref(),Some("/dev/cu.usbserial-410"),"same serial on another socket");
    }
    #[test] fn picks_the_ch340_call_out_device() {
        let ports=[p("/dev/tty.Bluetooth-Incoming-Port",None),p("/dev/tty.usbserial-110",Some((0x1A86,0x7523))),p("/dev/cu.usbserial-110",Some((0x1A86,0x7523))),
            p("/dev/cu.usbmodem1",Some((0x2341,0x0043)))];
        assert_eq!(pick(&ports).unwrap(),"/dev/cu.usbserial-110");
        assert!(!wch_driver_in_use(&ports));
    }
    #[test] fn prefers_apple_driver_and_flags_wch() {
        let ports=[p("/dev/cu.wchusbserial110",Some((0x1A86,0x7523))),p("/dev/cu.usbserial-110",Some((0x1A86,0x7523)))];
        assert_eq!(pick(&ports).unwrap(),"/dev/cu.usbserial-110");
        assert!(wch_driver_in_use(&ports));
    }
    #[test] fn refuses_none_or_two_radios() {
        assert!(pick(&[p("/dev/cu.usbmodem1",Some((0x2341,0x0043)))]).unwrap_err().contains("no (tr)uSDX"));
        let two=[p("/dev/cu.usbserial-110",Some((0x1A86,0x7523))),p("/dev/cu.usbserial-410",Some((0x1A86,0x7523)))];
        assert!(pick(&two).unwrap_err().contains("more than one"));
    }
    #[test] fn falls_back_to_name_without_usb_info() {
        assert_eq!(pick(&[p("/dev/tty.usbserial-410",None),p("/dev/cu.usbserial-410",None)]).unwrap(),"/dev/cu.usbserial-410");
    }
}
