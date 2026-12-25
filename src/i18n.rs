// Interface language. The program is written in English; Thai is looked up by the English
// text when it is drawn, so messages that are already on screen follow a language change too.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    English,
    Thai,
}

impl Lang {
    pub const ALL: [(Lang, &'static str, &'static str); 2] = [(Lang::English, "en", "EN"), (Lang::Thai, "th", "ไทย")];

    fn file() -> Option<std::path::PathBuf> {
        crate::ui_util::data_dir("APPDATA").map(|d| d.join("language.txt"))
    }

    pub fn load() -> Lang {
        let s = Lang::file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Lang::ALL.iter().find(|l| l.1 == s.trim()).map_or_else(Lang::of_system, |l| l.0)
    }

    /// Used until a language is chosen: Thai when Windows is set to Thailand.
    fn of_system() -> Lang {
        #[cfg(windows)]
        {
            extern "system" {
                fn GetUserDefaultLCID() -> u32;
            }
            const LANG_THAI: u32 = 0x1e;
            // SAFETY: takes no arguments and only returns a number.
            if unsafe { GetUserDefaultLCID() } & 0x3ff == LANG_THAI {
                return Lang::Thai;
            }
        }
        Lang::English
    }

    pub fn save(self) {
        if let Some(p) = Lang::file() {
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::write(p, Lang::ALL.iter().find(|l| l.0 == self).map_or("en", |l| l.1));
        }
    }
}

static THAI: AtomicBool = AtomicBool::new(false);

pub fn set(l: Lang) {
    THAI.store(l == Lang::Thai, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if THAI.load(Ordering::Relaxed) { Lang::Thai } else { Lang::English }
}

/// The Thai marks that stand above an upper vowel, and the first of the five private code points
/// under which `ui_util::raised_marks` offers them in a higher position.
pub const MARKS: std::ops::RangeInclusive<char> = '\u{E48}'..='\u{E4C}';
pub const RAISED: char = '\u{F70A}';
static RAISE: AtomicBool = AtomicBool::new(false);

/// The font for raised marks is loaded.
pub fn raise_marks() {
    RAISE.store(true, Ordering::Relaxed);
}

/// Text as it has to be drawn, so that tone marks do not cover upper vowels. Only for the screen.
pub fn raise(s: &str) -> String {
    if RAISE.load(Ordering::Relaxed) { raised(s) } else { s.to_string() }
}

fn raised(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut before = ' ';
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        let above = matches!(before, '\u{E31}' | '\u{E34}'..='\u{E37}' | '\u{E47}' | '\u{E4D}') || it.peek() == Some(&'\u{E33}');
        let up = MARKS.contains(&c) && above;
        out.push(if up { char::from_u32(RAISED as u32 + c as u32 - *MARKS.start() as u32).unwrap_or(c) } else { c });
        before = c;
    }
    out
}

/// A fixed text in the current language.
pub fn tr(s: &str) -> &str {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    if current() == Lang::English {
        return s;
    }
    let map = MAP.get_or_init(|| TEXTS.iter().map(|t| (t.0, &*raise(t.1).leak())).collect());
    map.get(s).copied().unwrap_or(s)
}

/// A finished message in the current language, e.g. "Device 5: 12 objects".
pub fn trm(s: &str) -> String {
    raise(&if current() == Lang::English { s.to_string() } else { thai_message(s) })
}

fn exact(s: &str) -> Option<&'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| TEXTS.iter().copied().collect()).get(s).copied()
}

fn thai_message(s: &str) -> String {
    static SORTED: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    if let Some(t) = exact(s) {
        return t.to_string();
    }
    // The most specific pattern wins.
    let patterns = SORTED.get_or_init(|| {
        let mut v = MESSAGES.to_vec();
        v.sort_by_key(|(en, _)| std::cmp::Reverse(en.replace("{}", "").len()));
        v
    });
    for (en, th) in patterns {
        if let Some(args) = captures(en, s) {
            let mut args = args.into_iter();
            let mut out = String::new();
            for (i, part) in th.split("{}").enumerate() {
                if i > 0 {
                    // A message can contain another one, e.g. "Cannot read settings: …".
                    out += &thai_message(args.next().unwrap_or_default());
                }
                out += part;
            }
            return out;
        }
    }
    s.to_string()
}

/// The texts in `s` at the places of `{}` in `pattern`.
fn captures<'a>(pattern: &str, s: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = pattern.split("{}");
    let mut rest = s.strip_prefix(parts.next()?)?;
    let parts: Vec<&str> = parts.collect();
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let at = if last { rest.len().checked_sub(p.len()).filter(|_| rest.ends_with(p))? } else { rest.find(p)? };
        out.push(&rest[..at]);
        rest = &rest[at + p.len()..];
    }
    (rest.is_empty() && !out.is_empty()).then_some(out)
}

/// Fixed texts. Names from the protocols and from device manuals stay in English.
#[rustfmt::skip]
const TEXTS: &[(&str, &str)] = &[
    // main window
    ("General", "ทั่วไป"),
    ("❓ How to use", "❓ วิธีใช้"),
    ("Set the IP of this computer", "ตั้งค่า IP ของเครื่องนี้"),
    ("Read and write registers", "อ่านและเขียนค่า register"),
    ("Find devices, command points", "ค้นหาอุปกรณ์และสั่งงาน"),
    ("Watch and write server values", "ดูและเขียนค่าบน server"),
    ("Network devices, UPS, printers", "อุปกรณ์เครือข่าย, UPS, เครื่องพิมพ์"),
    ("IP Changer", "ตั้งค่า IP"),
    ("System", "ตามระบบ"),
    ("Light", "สว่าง"),
    ("Dark", "มืด"),
    ("Help", "ช่วยเหลือ"),
    ("How to use", "วิธีใช้งาน"),
    ("Check for updates…", "ตรวจหาอัปเดต…"),
    ("About", "เกี่ยวกับโปรแกรม"),
    ("Collapse", "ย่อเมนู"),
    ("Expand", "ขยายเมนู"),
    // shared
    ("⚙ More settings", "⚙ ตั้งค่าเพิ่มเติม"),
    ("More ⏷", "เพิ่มเติม ⏷"),
    ("Not connected yet", "ยังไม่ได้เชื่อมต่อ"),
    ("IP address of the device", "IP ของอุปกรณ์"),
    ("Port", "พอร์ต"),
    ("Wait for an answer", "รอคำตอบ"),
    ("Retries", "ลองซ้ำ"),
    ("Repeat every", "อ่านซ้ำทุก"),
    ("Choose what to read", "เลือกสิ่งที่จะอ่าน"),
    ("Cancel", "ยกเลิก"),
    ("Clear", "ล้าง"),
    ("Copy", "คัดลอก"),
    ("Copy CSV", "คัดลอก CSV"),
    ("Add", "เพิ่ม"),
    ("Remove", "ลบ"),
    ("Name", "ชื่อ"),
    ("Value", "ค่า"),
    ("Value:", "ค่า:"),
    ("Type", "ชนิด"),
    ("Status", "สถานะ"),
    ("Connect", "เชื่อมต่อ"),
    ("Connected", "เชื่อมต่อแล้ว"),
    ("Disconnected", "ตัดการเชื่อมต่อแล้ว"),
    ("Not connected", "ยังไม่ได้เชื่อมต่อ"),
    // updates
    ("Software update", "อัปเดตโปรแกรม"),
    ("Checking for updates…", "กำลังตรวจหาเวอร์ชันใหม่…"),
    ("This is the latest version.", "เป็นเวอร์ชันล่าสุดแล้ว"),
    ("What's new", "มีอะไรใหม่"),
    ("Do not show this version again", "ไม่ต้องแจ้งเวอร์ชันนี้อีก"),
    ("Remind me later", "แจ้งเตือนภายหลัง"),
    ("Show this again the next time the program starts", "แจ้งอีกครั้งเมื่อเปิดโปรแกรมครั้งถัดไป"),
    ("Installing…", "กำลังติดตั้ง…"),
    ("It is used from the next start. Restarting closes open connections.", "จะเริ่มใช้เมื่อเปิดโปรแกรมใหม่ การเปิดใหม่จะตัดการเชื่อมต่อที่เปิดอยู่"),
    ("Restart now", "เปิดใหม่ตอนนี้"),
    ("Restart to update", "เปิดใหม่เพื่ออัปเดต"),
    ("Try again", "ลองอีกครั้ง"),
    ("No version has been published yet", "ยังไม่มีเวอร์ชันที่เผยแพร่"),
    ("GitHub is limiting requests from this network. Try again in an hour.", "GitHub จำกัดจำนวนครั้งจากเครือข่ายนี้ ลองใหม่ในอีกหนึ่งชั่วโมง"),
    ("The download is damaged (checksum does not match)", "ไฟล์ที่ดาวน์โหลดเสียหาย (checksum ไม่ตรง)"),
    ("macOS is running a temporary copy of the app. Move ANYSUPPLY Tool to Applications, open it from there, then update.", "macOS กำลังเปิดโปรแกรมจากสำเนาชั่วคราว ให้ย้าย ANYSUPPLY Tool ไปไว้ใน Applications เปิดจากที่นั่น แล้วค่อยอัปเดต"),
    ("Only the packaged app can update itself", "อัปเดตเองได้เฉพาะโปรแกรมที่แพ็กเป็นแอปแล้ว"),
    // IP Changer
    ("Set the IP address of this computer, or get it automatically", "ตั้ง IP ของเครื่องนี้เอง หรือรับอัตโนมัติ"),
    ("Choose the network adapter", "เลือกการ์ดเครือข่าย"),
    ("Automatic (DHCP)", "อัตโนมัติ (DHCP)"),
    ("Automatic", "อัตโนมัติ"),
    ("Set it myself", "กำหนดเอง"),
    ("The router gives this computer its IP address.", "เราเตอร์จะแจก IP ให้เครื่องนี้เอง"),
    ("The gateway may be left empty.", "เว้น Default gateway ว่างได้"),
    ("Needed for the internet. May be left empty for devices only.", "ต้องใส่ถ้าใช้อินเทอร์เน็ต ถ้าต่อกับอุปกรณ์อย่างเดียวเว้นว่างได้"),
    ("Changed, but not applied yet", "แก้ไขแล้ว แต่ยังไม่ได้นำไปใช้"),
    ("Shows the current settings again and drops what you typed", "แสดงค่าปัจจุบันของเครื่องอีกครั้ง และทิ้งค่าที่พิมพ์ไว้"),
    ("Disabled", "ปิดอยู่"),
    ("Internet Protocol Version 4 (TCP/IPv4) Properties", "ตั้งค่า Internet Protocol Version 4 (TCP/IPv4)"),
    ("⚠ Changing the IP needs administrator permission, only once.", "⚠ การเปลี่ยน IP ต้องขอสิทธิ์ผู้ดูแลเครื่องแค่ครั้งเดียว"),
    ("Allow once", "อนุญาตครั้งเดียว"),
    ("Waiting for administrator permission", "กำลังรอสิทธิ์ผู้ดูแลเครื่อง"),
    ("Ready — Windows will not ask for permission again", "พร้อมใช้งาน Windows จะไม่ขอสิทธิ์อีก"),
    ("The network adapter's name cannot be used", "ใช้ชื่อการ์ดเครือข่ายนี้ไม่ได้"),
    ("Windows did not finish changing the settings in time", "Windows เปลี่ยนค่าไม่เสร็จภายในเวลาที่กำหนด"),
    ("Refresh adapters", "โหลดรายการการ์ดเครือข่ายใหม่"),
    ("Up", "ใช้งานอยู่"),
    ("IP address", "IP address"),
    ("DNS servers", "DNS server"),
    ("Preferred DNS server:", "DNS server หลัก:"),
    ("Alternate DNS server:", "DNS server สำรอง:"),
    ("Preferred DNS server", "DNS server หลัก"),
    ("Alternate DNS server", "DNS server สำรอง"),
    ("  ✔  Apply  ", "  ✔  นำไปใช้  "),
    ("⟳  Reload", "⟳  โหลดค่าใหม่"),
    ("Loading network adapters", "กำลังโหลดการ์ดเครือข่าย"),
    ("No network adapter found", "ไม่พบการ์ดเครือข่าย"),
    ("administrator permission was cancelled", "ยกเลิกการขอสิทธิ์ผู้ดูแลเครื่อง"),
    // Modbus Poll
    ("Read and write values of Modbus devices", "อ่านและเขียนค่าของอุปกรณ์ Modbus"),
    ("Connect to the device", "เชื่อมต่ออุปกรณ์"),
    ("Type of connection", "แบบการเชื่อมต่อ"),
    ("Serial port", "พอร์ต Serial"),
    ("No serial port found", "ไม่พบพอร์ต Serial"),
    ("Port name", "ชื่อพอร์ต"),
    ("Pause between readings", "เว้นระหว่างการอ่าน"),
    ("Type of data", "ชนิดข้อมูล"),
    ("First address", "Address แรก"),
    ("A short number such as 1, or a full one such as 40001", "ใส่เลขสั้น เช่น 1 หรือเลขเต็ม เช่น 40001"),
    ("How many", "จำนวน"),
    ("Read every", "อ่านทุก"),
    ("01 Coils (0x) — on/off, read and write", "01 Coil (0x) เปิด/ปิด อ่านและเขียนได้"),
    ("02 Discrete Inputs (1x) — on/off, read only", "02 Discrete Input (1x) เปิด/ปิด อ่านอย่างเดียว"),
    ("03 Holding Registers (4x) — numbers, read and write", "03 Holding Register (4x) ตัวเลข อ่านและเขียนได้"),
    ("04 Input Registers (3x) — numbers, read only", "04 Input Register (3x) ตัวเลข อ่านอย่างเดียว"),
    ("Show as:", "แสดงเป็น:"),
    ("Signed (-32768 to 32767)", "Signed (-32768 ถึง 32767)"),
    ("Unsigned (0 to 65535)", "Unsigned (0 ถึง 65535)"),
    ("Long AB CD (32 bit)", "Long AB CD (32 บิต)"),
    ("Long CD AB (32 bit)", "Long CD AB (32 บิต)"),
    ("Float AB CD (decimals)", "Float AB CD (ทศนิยม)"),
    ("Float CD AB (decimals)", "Float CD AB (ทศนิยม)"),
    ("Write Single Coil (05)", "เขียน coil ตัวเดียว (05)"),
    ("Write Single Register (06)", "เขียน register ตัวเดียว (06)"),
    ("Write Multiple Coils (15)", "เขียน coil หลายตัว (15)"),
    ("Write Multiple Registers (16)", "เขียน register หลายตัว (16)"),
    ("Or click a value", "หรือคลิกที่ค่าในตาราง"),
    ("Click to write", "คลิกเพื่อเขียนค่า"),
    ("Enter the address of the device and press Connect", "ใส่ที่อยู่ของอุปกรณ์ แล้วกดเชื่อมต่อ"),
    ("Fill in steps 1 and 2, then press Connect. The values appear here.", "กรอกข้อ 1 และ 2 แล้วกดเชื่อมต่อ ค่าจะขึ้นตรงนี้"),
    ("Cannot reach the device", "ติดต่ออุปกรณ์ไม่ได้"),
    ("Check the IP address or serial port, the cable and the power. The program keeps trying.", "ตรวจ IP หรือพอร์ต Serial, สายสัญญาณ และไฟเลี้ยง โปรแกรมจะลองใหม่ให้เรื่อย ๆ"),
    ("The device does not give these values", "อุปกรณ์ไม่ส่งค่าชุดนี้มา"),
    ("Check the Slave ID, the type of data and the first address", "ตรวจ Slave ID, ชนิดข้อมูล และ Address แรก"),
    ("Reading values", "กำลังอ่านค่า"),
    ("Reset Counters", "ล้างตัวนับ"),
    ("Communication Traffic", "ข้อมูลที่รับส่ง"),
    ("⏹ Disconnect", "⏹ ตัดการเชื่อมต่อ"),
    ("▶ Connect", "▶ เชื่อมต่อ"),
    ("Offline", "ออฟไลน์"),
    ("Connecting", "กำลังเชื่อมต่อ"),
    ("Error", "ผิดพลาด"),
    ("Polling", "กำลังอ่านค่า"),
    ("No connection", "ไม่ได้เชื่อมต่อ"),
    ("connecting...", "กำลังเชื่อมต่อ..."),
    ("(none)", "(ไม่มี)"),
    ("Refresh port list", "โหลดรายการพอร์ตใหม่"),
    ("First address is 1", "Address แรกคือ 1"),
    ("On: 1 is the first address, as in Niagara (modbus:1, 40001).\nOff: 0 is the first address.", "ติ๊ก: address แรกคือ 1 แบบเดียวกับ Niagara (modbus:1, 40001)\nไม่ติ๊ก: address แรกคือ 0"),
    ("Enter an address from 0 to 65535", "ใส่ address ตั้งแต่ 0 ถึง 65535"),
    ("On", "เปิด (1)"),
    ("Off", "ปิด (0)"),
    ("Values (0/1):", "ค่า (0/1):"),
    ("Values:", "ค่า:"),
    ("separated by space or comma", "คั่นด้วยเว้นวรรคหรือจุลภาค"),
    ("Sending...", "กำลังส่ง..."),
    ("Enter exactly one 16-bit value", "ใส่ค่า 16 บิตเพียงค่าเดียว"),
    ("Enter 1 to 1968 coil values (0/1)", "ใส่ค่า coil (0/1) ได้ 1 ถึง 1968 ค่า"),
    ("Enter 1 to 123 registers", "ใส่ค่า register ได้ 1 ถึง 123 ตัว"),
    ("Continue", "ดูต่อ"),
    ("Stop", "หยุด"),
    ("a coil", "coil"),
    ("a holding register", "holding register"),
    ("Timeout Error", "อุปกรณ์ไม่ตอบภายในเวลาที่ตั้ง (Timeout Error)"),
    ("Illegal Function", "อุปกรณ์ไม่รองรับ Function นี้ (Illegal Function)"),
    ("Illegal Data Address", "ไม่มี address นี้ในอุปกรณ์ (Illegal Data Address)"),
    ("Illegal Data Value", "อุปกรณ์ไม่รับค่านี้ (Illegal Data Value)"),
    ("connection closed by remote device", "อุปกรณ์ปิดการเชื่อมต่อ"),
    // BACnet
    ("Find BACnet/IP devices, read their values and command points", "ค้นหาอุปกรณ์ BACnet/IP อ่านค่า และสั่งงาน point"),
    ("Find devices", "ค้นหาอุปกรณ์"),
    ("🔍 Find devices", "🔍 ค้นหาอุปกรณ์"),
    ("Press Find devices", "กดค้นหาอุปกรณ์"),
    ("Network", "เครือข่าย"),
    ("All networks", "ทุกเครือข่าย"),
    ("Or enter the IP of a device", "หรือใส่ IP ของอุปกรณ์เอง"),
    ("Wait for devices", "รออุปกรณ์ตอบ"),
    ("Only device numbers", "เฉพาะหมายเลข"),
    ("No devices yet", "ยังไม่มีอุปกรณ์"),
    ("Press Find devices. This computer must be in the same network as the devices.", "กดค้นหาอุปกรณ์ เครื่องนี้ต้องอยู่เครือข่ายเดียวกับอุปกรณ์"),
    ("🔍 Name or number", "🔍 ชื่อหรือหมายเลข"),
    ("Read any property", "อ่าน property อื่น"),
    ("BAC0 is not installed yet", "ยังไม่ได้ติดตั้ง BAC0"),
    ("Getting the program ready", "กำลังเตรียมโปรแกรม"),
    ("The first time, it downloads what BACnet needs (about 30 MB). After that it opens right away.", "ครั้งแรกโปรแกรมจะโหลดส่วนที่ BACnet ต้องใช้ (ประมาณ 30 MB) ครั้งต่อไปเปิดใช้ได้ทันที"),
    ("Open the program now", "เปิดโปรแกรมเลย"),
    ("Everything except BACnet already works.", "ตอนนี้ใช้ได้ทุกอย่างยกเว้น BACnet"),
    ("BACnet is not ready yet", "BACnet ยังไม่พร้อมใช้"),
    ("This page needs a download of about 30 MB. It is only done once.", "หน้านี้ต้องโหลดส่วนเสริมก่อน ประมาณ 30 MB ทำแค่ครั้งเดียว"),
    ("Check that this computer is connected to the internet, then try again.", "ตรวจว่าเครื่องนี้ต่ออินเทอร์เน็ตอยู่ แล้วลองอีกครั้ง"),
    ("Getting ready", "กำลังเตรียม"),
    ("Downloading Python", "กำลังดาวน์โหลด Python"),
    ("Unpacking Python", "กำลังแตกไฟล์ Python"),
    ("Installing BAC0", "กำลังติดตั้ง BAC0"),
    ("BACnet is ready to use", "BACnet พร้อมใช้งานแล้ว"),
    ("Who-Is sent, waiting for I-Am ...", "ส่ง Who-Is แล้ว กำลังรออุปกรณ์ตอบ ..."),
    ("Reading device object ...", "กำลังอ่านข้อมูลอุปกรณ์ ..."),
    ("Devices", "อุปกรณ์"),
    ("Instance", "หมายเลข"),
    ("Name / Address", "ชื่อ / ที่อยู่"),
    ("Reading object list ...", "กำลังอ่านรายการ object ..."),
    ("Index", "ลำดับ (Index)"),
    ("Read", "อ่าน"),
    ("Reading property ...", "กำลังอ่าน property ..."),
    ("ReadProperty OK", "อ่าน property สำเร็จ"),
    ("Result:", "ผลลัพธ์:"),
    ("⟳ Refresh", "⟳ อ่านค่าใหม่"),
    ("Units", "หน่วย"),
    ("Timeout — no response", "อุปกรณ์ไม่ตอบภายในเวลาที่ตั้ง"),
    ("BAC0 does not answer", "BAC0 ไม่ตอบ"),
    ("BAC0 stopped unexpectedly", "BAC0 หยุดทำงานเอง"),
    ("BAC0 is not running", "BAC0 ยังไม่ทำงาน"),
    // OPC UA
    ("Watch and write the values of an OPC UA server", "ดูและเขียนค่าของ OPC UA server"),
    ("Connect to the server", "เชื่อมต่อ server"),
    ("Address of the server", "ที่อยู่ของ server"),
    ("Server needs a login", "ต้องล็อกอิน"),
    ("User", "ชื่อผู้ใช้"),
    ("Password", "รหัสผ่าน"),
    ("Security", "ความปลอดภัย"),
    ("Enter the address of the server and press Connect", "ใส่ที่อยู่ของ server แล้วกดเชื่อมต่อ"),
    ("Enter the address of the server and press Connect. Its folders and values appear here.", "ใส่ที่อยู่ของ server แล้วกดเชื่อมต่อ โฟลเดอร์และค่าจะขึ้นตรงนี้"),
    ("Values on the server", "ค่าบน server"),
    ("Double-click a value 🔹 to watch it", "ดับเบิลคลิกค่า 🔹 เพื่อเฝ้าดู"),
    ("Choose the values to watch", "เลือกค่าที่จะเฝ้าดู"),
    ("Open a folder on the left and double-click a value", "เปิดโฟลเดอร์ด้านซ้าย แล้วดับเบิลคลิกค่าที่ต้องการ"),
    ("Add by NodeId", "เพิ่มด้วย NodeId"),
    ("Get Endpoints", "ดูแบบที่ server รองรับ"),
    ("Requesting endpoints ...", "กำลังถาม server ..."),
    ("Reload tree", "โหลดโครงสร้างใหม่"),
    ("(empty)", "(ว่าง)"),
    ("Attributes", "Attribute"),
    ("➕ Add to watch", "➕ เพิ่มในรายการเฝ้าดู"),
    ("Watch list", "รายการเฝ้าดู"),
    ("e.g. ns=2;s=Channel1.Device1.Tag1 or ns=3;i=1001", "เช่น ns=2;s=Channel1.Device1.Tag1 หรือ ns=3;i=1001"),
    ("Read now", "อ่านตอนนี้"),
    ("Source time", "เวลาของค่า"),
    ("Connected to OPC UA server", "เชื่อมต่อ OPC UA server แล้ว"),
    ("Disconnected from OPC UA server", "ตัดการเชื่อมต่อ OPC UA server แล้ว"),
    ("Connection failed", "เชื่อมต่อไม่สำเร็จ"),
    ("Connection timeout", "เชื่อมต่อไม่สำเร็จ server ไม่ตอบภายในเวลาที่ตั้ง"),
    // SNMP
    ("Read and write values of network devices, UPS and printers", "อ่านและเขียนค่าของอุปกรณ์เครือข่าย, UPS และเครื่องพิมพ์"),
    ("Which device", "เลือกอุปกรณ์"),
    ("Like a password for reading. Often public.", "เหมือนรหัสผ่านสำหรับอ่าน ส่วนใหญ่คือ public"),
    ("Version", "เวอร์ชัน"),
    ("Most values to read", "อ่านไม่เกิน (ค่า)"),
    ("Common values", "ค่าที่ใช้บ่อย"),
    ("Other (enter the OID)", "อื่น ๆ (ใส่ OID เอง)"),
    ("About the device", "ข้อมูลอุปกรณ์"),
    ("Description", "รายละเอียดอุปกรณ์"),
    ("Time since start", "เวลาที่เปิดเครื่องมา"),
    ("Location", "สถานที่ติดตั้ง"),
    ("Network ports", "พอร์ตเครือข่าย"),
    ("Network ports (64-bit counters)", "พอร์ตเครือข่าย (ตัวนับ 64 บิต)"),
    ("Computer: CPU, memory, disks", "คอมพิวเตอร์: CPU, หน่วยความจำ, ดิสก์"),
    ("UPS: battery, power", "UPS: แบตเตอรี่, ไฟฟ้า"),
    ("Values of the manufacturer", "ค่าเฉพาะของผู้ผลิต"),
    ("▶ Read", "▶ อ่านค่า"),
    ("Get: only this OID", "Get: เฉพาะ OID นี้"),
    ("Get Next: the OID after this", "Get Next: OID ถัดไป"),
    ("Walk: everything below this OID", "Walk: ทุกค่าใต้ OID นี้"),
    ("Enter the IP address of the device, choose what to read and press Read", "ใส่ IP ของอุปกรณ์ เลือกสิ่งที่จะอ่าน แล้วกดอ่านค่า"),
    ("Fill in steps 1 and 2, then press Read. The values appear here.", "กรอกข้อ 1 และ 2 แล้วกดอ่านค่า ค่าจะขึ้นตรงนี้"),
    ("The device has no values at this OID", "อุปกรณ์ไม่มีค่าที่ OID นี้"),
    ("No values yet", "ยังไม่มีค่า"),
    ("Sending request ...", "กำลังส่งคำขอ ..."),
    ("Timeout — no response (check IP, community string and version)", "อุปกรณ์ไม่ตอบ ตรวจ IP, community และเวอร์ชัน"),
    ("OID is empty", "ยังไม่ได้ใส่ OID"),
    ("OID must start with 0.x, 1.x or 2.x", "OID ต้องขึ้นต้นด้วย 0.x, 1.x หรือ 2.x"),
    // write a value
    ("✏ Write...", "✏ เขียนค่า..."),
    ("Or double-click a value", "หรือดับเบิลคลิกที่ค่า"),
    ("Or double-click an object", "หรือดับเบิลคลิกที่ object"),
    ("Write a value", "เขียนค่า / สั่งงาน"),
    ("Write", "เขียน"),
    ("Written", "เขียนแล้ว"),
    ("Release", "คืนการควบคุม"),
    ("Removes the value at this priority, so that the controller decides again", "ลบค่าที่ priority นี้ออก เพื่อให้ controller กลับไปควบคุมเอง"),
    ("Writing changes the real device", "การเขียนจะเปลี่ยนค่าในอุปกรณ์จริง"),
    ("Object:", "Object:"),
    ("Name:", "ชื่อ:"),
    ("Type:", "ชนิด:"),
    ("Value now:", "ค่าตอนนี้:"),
    ("New value:", "ค่าใหม่:"),
    ("Priority:", "Priority:"),
    ("Priorities in use:", "Priority ที่ใช้อยู่:"),
    ("none", "ไม่มี"),
    ("This object has no priorities", "object นี้ไม่มี priority"),
    ("Manual life safety", "ความปลอดภัยชีวิต สั่งด้วยมือ"),
    ("Automatic life safety", "ความปลอดภัยชีวิต อัตโนมัติ"),
    ("Critical equipment", "ป้องกันอุปกรณ์สำคัญ"),
    ("Minimum on/off", "เวลาเปิด/ปิดขั้นต่ำ"),
    ("Manual operator", "ผู้ใช้สั่งด้วยมือ"),
    ("Lowest", "ต่ำสุด"),
    ("Write community:", "Community สำหรับเขียน:"),
    ("Values of this type cannot be written with this tool", "เครื่องมือนี้เขียนค่าชนิดนี้ไม่ได้"),
    ("The server sent no value", "server ไม่ได้ส่งค่ามา"),
];

/// Messages with changing parts.
#[rustfmt::skip]
const MESSAGES: &[(&str, &str)] = &[
    ("{} theme", "ธีม{}"),
    ("'{}' is not a valid {} value", "'{}' ไม่ใช่ค่าแบบ {} ที่ถูกต้อง"),
    ("Written: {}", "เขียนแล้ว: {}"),
    ("Cannot write {}: {}", "เขียน {} ไม่สำเร็จ: {}"),
    ("Theme: {} (click to change)", "ธีม: {} (คลิกเพื่อเปลี่ยน)"),
    ("Version {}", "เวอร์ชัน {}"),
    // updates
    ("Update to v{}", "อัปเดตเป็น v{}"),
    ("Installed: v{}", "เวอร์ชันที่ใช้อยู่: v{}"),
    ("Version {} is available", "มีเวอร์ชันใหม่ {}"),
    ("Update ({} MB)", "อัปเดต ({} MB)"),
    ("Downloading version {}…", "กำลังดาวน์โหลดเวอร์ชัน {}…"),
    ("Version {} is installed.", "ติดตั้งเวอร์ชัน {} แล้ว"),
    ("GitHub answered with HTTP {}", "GitHub ตอบกลับด้วย HTTP {}"),
    ("Version {} has no file for this computer ({})", "เวอร์ชัน {} ไม่มีไฟล์สำหรับเครื่องนี้ ({})"),
    ("Cannot replace the program: {}", "แทนที่โปรแกรมเดิมไม่ได้: {}"),
    ("Cannot write to {}: {}", "เขียนลง {} ไม่ได้: {}"),
    ("Cannot start the new version: {}", "เปิดเวอร์ชันใหม่ไม่ได้: {}"),
    // IP Changer
    ("Reading settings of \"{}\"", "กำลังอ่านค่าของ \"{}\""),
    ("Applying settings to \"{}\"", "กำลังตั้งค่า \"{}\""),
    ("Settings applied to \"{}\"", "ตั้งค่า \"{}\" แล้ว"),
    ("Settings applied to \"{}\" (could not reload them: {})", "ตั้งค่า \"{}\" แล้ว (แต่อ่านค่ากลับมาไม่ได้: {})"),
    ("Loaded settings of \"{}\"", "โหลดค่าของ \"{}\" แล้ว"),
    ("Cannot read settings: {}", "อ่านค่าไม่ได้: {}"),
    ("Cannot list adapters: {}", "โหลดรายการการ์ดเครือข่ายไม่ได้: {}"),
    ("{} \"{}\" is not a valid IPv4 address", "{} \"{}\" ไม่ใช่ IPv4 ที่ถูกต้อง"),
    ("Subnet mask {} is not valid", "Subnet mask {} ไม่ถูกต้อง"),
    ("Default gateway {} is not in the same subnet as {}/{}", "Default gateway {} อยู่คนละ subnet กับ {}/{}"),
    ("Cannot set up administrator permission (code {})", "ตั้งค่าสิทธิ์ผู้ดูแลเครื่องไม่ได้ (code {})"),
    ("Failed: {}", "ไม่สำเร็จ: {}"),
    ("Also set: {} — kept, unless you clear both fields", "ตั้งไว้ด้วย: {} จะเก็บไว้ เว้นแต่ลบทั้งสองช่อง"),
    // Modbus Poll
    ("Connected: {} — response {} ms, {} readings, {} failed", "เชื่อมต่อแล้ว: {} ตอบใน {} ms อ่านแล้ว {} ครั้ง ไม่สำเร็จ {} ครั้ง"),
    ("{} — {} of {} readings failed", "{} ไม่สำเร็จ {} จาก {} ครั้ง"),
    ("Reads {} to {}", "อ่าน {} ถึง {}"),
    ("No connection: {}", "ไม่ได้เชื่อมต่อ: {}"),
    ("\"{}\" is not a Modbus address such as 40001", "\"{}\" ไม่ใช่ address ของ Modbus เช่น 40001"),
    ("{} is not {}", "{} ไม่ใช่ {}"),
    ("\"{}\" is not a number", "\"{}\" ไม่ใช่ตัวเลข"),
    ("{} is out of 16-bit range", "{} เกินช่วง 16 บิต"),
    ("{} is out of 32-bit range", "{} เกินช่วง 32 บิต"),
    ("\"{}\" is not a 16-bit hex value", "\"{}\" ไม่ใช่เลขฐานสิบหก 16 บิต"),
    ("\"{}\" is not a 16-bit binary value", "\"{}\" ไม่ใช่เลขฐานสอง 16 บิต"),
    ("\"{}\" is not a float", "\"{}\" ไม่ใช่เลขทศนิยม"),
    ("\"{}\" is not 0/1", "\"{}\" ไม่ใช่ 0 หรือ 1"),
    ("{} lines", "{} บรรทัด"),
    ("Exception {}h: {}", "Exception {}h: {}"),
    ("Communication error: {}", "สื่อสารผิดพลาด: {}"),
    ("Invalid response: {}", "คำตอบไม่ถูกต้อง: {}"),
    ("{} — reconnecting", "{} กำลังเชื่อมต่อใหม่"),
    ("Cannot resolve \"{}\": {}", "หาที่อยู่ของ \"{}\" ไม่ได้: {}"),
    ("Cannot connect to {}: {}", "เชื่อมต่อ {} ไม่ได้: {}"),
    ("Cannot open {}: {}", "เปิด {} ไม่ได้: {}"),
    // BACnet
    ("📋 Read the objects of device {}", "📋 อ่านรายการ object ของอุปกรณ์ {}"),
    ("UDP {} is in use by another program — close it to use BAC0", "มีโปรแกรมอื่นใช้ UDP {} อยู่ ปิดโปรแกรมนั้นก่อนใช้ BAC0"),
    ("Cannot download Python: {}", "ดาวน์โหลด Python ไม่ได้: {}"),
    ("Cannot unpack Python: {}", "แตกไฟล์ Python ไม่ได้: {}"),
    ("Cannot install BAC0: {}", "ติดตั้ง BAC0 ไม่ได้: {}"),
    ("Cannot start BAC0: {}", "เปิด BAC0 ไม่ได้: {}"),
    ("{} device(s) answered — {} in list", "มีอุปกรณ์ตอบ {} ตัว ในรายการมี {} ตัว"),
    ("Found {} BACnet device(s)", "พบอุปกรณ์ BACnet {} ตัว"),
    ("Device {}: {} objects", "อุปกรณ์ {}: มี {} object"),
    ("Device {}: {} objects loaded", "อุปกรณ์ {}: โหลดแล้ว {} object"),
    ("Device {}: {}", "อุปกรณ์ {}: {}"),
    ("Device {}", "อุปกรณ์ {}"),
    ("Values refreshed (#{})", "อ่านค่าใหม่แล้ว (ครั้งที่ {})"),
    ("Refresh failed at {}: {}", "อ่านค่าใหม่ไม่สำเร็จที่ {}: {}"),
    ("Reading object list {}/{}", "กำลังอ่านรายการ object {}/{}"),
    ("Reading objects {}/{}", "กำลังอ่าน object {}/{}"),
    ("{} is not a valid broadcast or device address", "{} ไม่ใช่ที่อยู่ broadcast หรือที่อยู่อุปกรณ์ที่ถูกต้อง"),
    ("No network interface can reach {}", "ไม่มีการ์ดเครือข่ายที่ไปถึง {}"),
    // OPC UA
    ("Server offers {} endpoint(s)", "server รองรับ {} แบบ"),
    ("GetEndpoints: {}", "ถาม server ไม่สำเร็จ: {}"),
    ("GetEndpoints failed: {}", "ถาม server ไม่สำเร็จ: {}"),
    ("Server has no endpoint {} (use Get Endpoints)", "server ไม่รองรับ {} กด \"ดูแบบที่ server รองรับ\" ก่อน"),
    ("Connected to {}", "เชื่อมต่อ {} แล้ว"),
    ("Connecting to {}", "กำลังเชื่อมต่อ {}"),
    ("Connecting to {} (first secure connect creates a client certificate — this can take a while) ...", "กำลังเชื่อมต่อ {} (ครั้งแรกที่ใช้แบบเข้ารหัสต้องสร้าง certificate อาจใช้เวลาสักครู่) ..."),
    ("Connection failed: {}", "เชื่อมต่อไม่สำเร็จ: {}"),
    ("Connection lost: {}", "การเชื่อมต่อหลุด: {}"),
    ("Browse {}: {}", "ดูโครงสร้าง {} ไม่ได้: {}"),
    ("Read: {}", "อ่านค่าไม่ได้: {}"),
    ("Read attributes: {}", "อ่าน attribute ไม่ได้: {}"),
    ("Invalid NodeId '{}'", "NodeId '{}' ไม่ถูกต้อง"),
    // SNMP
    ("Walking {} ...", "กำลัง Walk {} ..."),
    ("Walking ... {} values", "กำลัง Walk ... ได้ {} ค่า"),
    ("Refreshing {} OIDs ...", "กำลังอ่านใหม่ {} OID ..."),
    ("Walk finished — {} values", "Walk เสร็จแล้ว ได้ {} ค่า"),
    ("{}: {} value(s) in {} ms, {} OID(s) rejected by the agent", "{}: ได้ {} ค่าใน {} ms อุปกรณ์ปฏิเสธ {} OID"),
    ("{} OK — {} value(s) in {} ms", "{} สำเร็จ ได้ {} ค่าใน {} ms"),
    ("Copied {} rows to clipboard", "คัดลอก {} แถวแล้ว"),
    ("{} rows", "{} แถว"),
    ("Invalid OID part: '{}'", "OID มีส่วนที่ไม่ถูกต้อง: '{}'"),
    ("Agent error: {}", "อุปกรณ์แจ้งข้อผิดพลาด: {}"),
    ("Receive failed: {}", "รับข้อมูลไม่สำเร็จ: {}"),
];

/// Names that are the same in both languages.
#[cfg(test)]
const SAME: &[&str] = &[
    "ANYSUPPLY", "ANYSUPPLY Tool", "IP address:", "Subnet mask:", "Default gateway:", "Slave ID:", "Function:", "Address:", "Address",
    "Baud rate", "Data bits", "Parity", "Stop bits", "Property ID", "NodeId:", "OID:",
];

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The program's sources without their tests and this file.
    fn sources() -> Vec<String> {
        fn walk(d: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if p.is_dir() {
                    walk(&p, out);
                } else if name.ends_with(".rs") && name != "tests.rs" && name != "i18n.rs" {
                    let s = std::fs::read_to_string(p).unwrap();
                    out.push(s.split("#[cfg(test)]\nmod tests {").next().unwrap().to_string());
                }
            }
        }
        let mut out = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    /// The string literal at the start of `s`, with `{…}` written as `{}`.
    fn literal(s: &str) -> Option<String> {
        let mut out = String::new();
        let mut it = s.strip_prefix('"')?.chars();
        loop {
            match it.next()? {
                '"' => return Some(out),
                '\\' => match it.next()? {
                    'n' => out.push('\n'),
                    c => out.push(c),
                },
                '{' => {
                    out += "{}";
                    it.by_ref().find(|c| *c == '}')?;
                }
                c => out.push(c),
            }
        }
    }

    pub fn known(s: &str) -> bool {
        exact(s).is_some() || SAME.contains(&s)
    }

    /// Every text that is drawn has a translation, or is meant to stay as it is.
    #[test]
    fn everything_is_translated() {
        let mut missing = Vec::new();
        for s in sources() {
            for call in ["tr(", "primary_button(ui, ", "Success, ", "Info, ", "RichText::new(", "ui.label(", "ui.button(", "ui.strong(", "ui.weak(", "on_hover_text(", "loading_state(ui, "] {
                for (i, _) in s.match_indices(call) {
                    if s[..i].ends_with(|c: char| c == '_' || c.is_alphanumeric()) {
                        continue; // write_str(
                    }
                    if let Some(t) = literal(&s[i + call.len()..]) {
                        let word = t.chars().filter(|c| c.is_ascii_alphabetic()).count() > 1;
                        if word && !known(&t) {
                            missing.push(t);
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    /// A translation whose English text was changed would silently stop working.
    #[test]
    fn translations_match_the_program() {
        let mut used = HashSet::new();
        for s in sources() {
            for (i, _) in s.match_indices('"') {
                used.extend(literal(&s[i..]));
            }
        }
        // Texts that the program puts together from parts or gets from the system.
        let built = ["Up", "Failed: {}", "Agent error: {}", "Connect", "Version {}",
            "Connecting to {} (first secure connect creates a client certificate — this can take a while) ..."];
        let stale: Vec<_> = TEXTS.iter().chain(MESSAGES).map(|t| t.0).filter(|t| !used.contains(*t) && !built.contains(t)).collect();
        assert!(stale.is_empty(), "{stale:#?}");
        for (en, th) in MESSAGES {
            assert_eq!(en.matches("{}").count(), th.matches("{}").count(), "{en}");
        }
        let keys: HashSet<_> = TEXTS.iter().map(|t| t.0).collect();
        assert_eq!(keys.len(), TEXTS.len(), "a text is listed twice");
    }

    #[test]
    fn messages() {
        assert_eq!(thai_message("Device 5: 12 objects loaded"), "อุปกรณ์ 5: โหลดแล้ว 12 object");
        assert_eq!(thai_message("Device 5: Timeout — no response"), "อุปกรณ์ 5: อุปกรณ์ไม่ตอบภายในเวลาที่ตั้ง");
        assert_eq!(thai_message("Exception 02h: Illegal Data Address"), "Exception 02h: ไม่มี address นี้ในอุปกรณ์ (Illegal Data Address)");
        assert_eq!(thai_message("Preferred DNS server \"x\" is not a valid IPv4 address"), "DNS server หลัก \"x\" ไม่ใช่ IPv4 ที่ถูกต้อง");
        assert_eq!(thai_message("something else"), "something else");
        assert_eq!(captures("a{}b{}c", "a1b2c"), Some(vec!["1", "2"]));
        assert_eq!(captures("ab{}b", "ab"), None);
    }

    #[test]
    fn marks_above_vowels_are_raised() {
        assert_eq!(raised("ตั้งค่า ที่ น้ำ สิทธิ์"), "ตั\u{F70B}งค่า ที\u{F70A} น\u{F70B}ำ สิทธิ\u{F70E}");
    }
}
