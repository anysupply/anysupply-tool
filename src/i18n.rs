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
    pub const ALL: [(Lang, &'static str, &'static str); 2] = [(Lang::English, "en", "English"), (Lang::Thai, "th", "ไทย")];

    fn file() -> Option<std::path::PathBuf> {
        crate::ui_util::data_dir("APPDATA").map(|d| d.join("language.txt"))
    }

    pub fn load() -> Lang {
        let s = Lang::file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Lang::ALL.iter().find(|l| l.1 == s.trim()).map_or(Lang::English, |l| l.0)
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

/// A fixed text in the current language.
pub fn tr(s: &str) -> &str {
    if current() == Lang::English { s } else { exact(s).unwrap_or(s) }
}

/// A finished message in the current language, e.g. "Device 5: 12 objects".
pub fn trm(s: &str) -> String {
    if current() == Lang::English { s.to_string() } else { thai_message(s) }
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
    ("File", "ไฟล์"),
    ("Exit", "ออกจากโปรแกรม"),
    ("Tools", "เครื่องมือ"),
    ("View", "มุมมอง"),
    ("Theme", "ธีม"),
    ("System", "ตามระบบ"),
    ("Light", "สว่าง"),
    ("Dark", "มืด"),
    ("Cmd+Shift+L  toggle light / dark", "Cmd+Shift+L  สลับสว่าง / มืด"),
    ("Ctrl+Shift+L  toggle light / dark", "Ctrl+Shift+L  สลับสว่าง / มืด"),
    ("Help", "ช่วยเหลือ"),
    ("How to use", "วิธีใช้งาน"),
    ("General menus", "เมนูทั่วไป"),
    ("Check for updates…", "ตรวจหาอัปเดต…"),
    ("About", "เกี่ยวกับโปรแกรม"),
    ("Collapse", "ย่อเมนู"),
    ("Expand", "ขยายเมนู"),
    ("IPv4, mask, gateway, DNS", "ตั้งค่า IP, Gateway, DNS"),
    ("RTU · TCP · RTU over TCP", "อ่านและเขียนค่า Modbus"),
    ("Who-Is · objects · commands", "ค้นหาอุปกรณ์ · สั่งงาน"),
    ("Browse · watch · write", "ดูโครงสร้าง · อ่านเขียนค่า"),
    ("Get · Walk · Set", "อ่านเขียนค่าอุปกรณ์เครือข่าย"),
    // shared
    ("OK", "ตกลง"),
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
    ("Timeout:", "รอคำตอบ:"),
    ("Retries:", "ลองซ้ำ:"),
    ("Connect", "เชื่อมต่อ"),
    ("Disconnect", "ตัดการเชื่อมต่อ"),
    ("Connected", "เชื่อมต่อแล้ว"),
    ("Disconnected", "ตัดการเชื่อมต่อแล้ว"),
    ("Not connected", "ยังไม่ได้เชื่อมต่อ"),
    ("Auto refresh every", "อ่านซ้ำทุก"),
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
    ("Internet Protocol Version 4 (TCP/IPv4) Properties", "ตั้งค่า Internet Protocol Version 4 (TCP/IPv4)"),
    ("⚠ Not running as Administrator — changes will fail.", "⚠ ไม่ได้เปิดแบบ Administrator จึงเปลี่ยนค่าไม่ได้"),
    ("Restart as Admin", "เปิดใหม่แบบ Admin"),
    ("Network adapter", "การ์ดเครือข่าย"),
    ("Refresh adapters", "โหลดรายการการ์ดเครือข่ายใหม่"),
    ("Up", "ใช้งานอยู่"),
    ("IP address", "IP address"),
    ("Obtain an IP address automatically", "รับ IP address อัตโนมัติ (DHCP)"),
    ("Use the following IP address:", "ใช้ IP address ต่อไปนี้:"),
    ("DNS servers", "DNS server"),
    ("Obtain DNS server address automatically", "รับ DNS server อัตโนมัติ"),
    ("Use the following DNS server addresses:", "ใช้ DNS server ต่อไปนี้:"),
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
    ("Modbus master — Serial RTU, Modbus TCP/IP, RTU over TCP/IP", "Modbus master สำหรับ Serial RTU, Modbus TCP/IP และ RTU over TCP/IP"),
    ("Connection", "การเชื่อมต่อ"),
    ("Connect...", "เชื่อมต่อ..."),
    ("Quick Connect", "เชื่อมต่อทันที"),
    ("Setup", "ตั้งค่า"),
    ("Read/Write Definition...", "กำหนดจุดที่อ่าน..."),
    ("Read/Write Definition", "กำหนดจุดที่อ่าน"),
    ("Reset Counters", "ล้างตัวนับ"),
    ("Functions", "ฟังก์ชัน"),
    ("Communication Traffic...", "ข้อมูลที่รับส่ง..."),
    ("Communication Traffic", "ข้อมูลที่รับส่ง"),
    ("Display", "การแสดงผล"),
    ("Modbus addresses (40001)", "แสดงเลขแบบ Modbus (40001)"),
    ("⏹ Disconnect", "⏹ ตัดการเชื่อมต่อ"),
    ("▶ Connect", "▶ เชื่อมต่อ"),
    ("Connection...", "การเชื่อมต่อ..."),
    ("Format:", "รูปแบบ:"),
    ("Traffic", "ข้อมูลรับส่ง"),
    ("Offline", "ออฟไลน์"),
    ("Connecting", "กำลังเชื่อมต่อ"),
    ("Error", "ผิดพลาด"),
    ("Polling", "กำลังอ่านค่า"),
    ("No connection", "ไม่ได้เชื่อมต่อ"),
    ("connecting...", "กำลังเชื่อมต่อ..."),
    ("Double-click to write", "ดับเบิลคลิกเพื่อเขียนค่า"),
    ("Connection Setup", "ตั้งค่าการเชื่อมต่อ"),
    ("Connection:", "แบบการเชื่อมต่อ:"),
    ("Serial port:", "พอร์ต Serial:"),
    ("(none)", "(ไม่มี)"),
    ("Select", "เลือก"),
    ("Refresh port list", "โหลดรายการพอร์ตใหม่"),
    ("Server port:", "พอร์ต:"),
    ("Response timeout [ms]:", "เวลารอคำตอบ [ms]:"),
    ("Delay between polls [ms]:", "เว้นระหว่างการอ่าน [ms]:"),
    ("Quantity:", "จำนวน:"),
    ("Scan rate [ms]:", "อ่านทุก [ms]:"),
    ("First address is 1", "Address แรกคือ 1"),
    ("On: 1 is the first address, as in Niagara (modbus:1, 40001).\nOff: 0 is the first address.", "ติ๊ก: address แรกคือ 1 แบบเดียวกับ Niagara (modbus:1, 40001)\nไม่ติ๊ก: address แรกคือ 0"),
    ("Address + quantity exceeds 65535", "Address รวมกับจำนวนเกิน 65535"),
    ("Enter an address from 0 to 65535", "ใส่ address ตั้งแต่ 0 ถึง 65535"),
    ("On", "เปิด (1)"),
    ("Off", "ปิด (0)"),
    ("Values (0/1):", "ค่า (0/1):"),
    ("Values:", "ค่า:"),
    ("separated by space or comma", "คั่นด้วยเว้นวรรคหรือจุลภาค"),
    ("Send", "ส่ง"),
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
    ("Discover devices, read and write objects (UDP 47808)", "ค้นหาอุปกรณ์ อ่านและเขียนค่า object (UDP 47808)"),
    ("Engine:", "ระบบที่ใช้:"),
    ("Built-in", "ในตัวโปรแกรม"),
    ("⬇ Install BAC0", "⬇ ติดตั้ง BAC0"),
    ("Downloads BAC0 from PyPI into a private Python environment (needs Python 3.10+)", "ดาวน์โหลด BAC0 จาก PyPI ไว้ใน Python แยกของโปรแกรม (ต้องมี Python 3.10 ขึ้นไป)"),
    ("Installing BAC0 ...", "กำลังติดตั้ง BAC0 ..."),
    ("BAC0 installed", "ติดตั้ง BAC0 แล้ว"),
    ("BAC0 installed — press Who-Is", "ติดตั้ง BAC0 แล้ว กด Who-Is ได้เลย"),
    ("Press Who-Is to discover BACnet/IP devices (UDP 47808)", "กด Who-Is เพื่อค้นหาอุปกรณ์ BACnet/IP (UDP 47808)"),
    ("Subnets", "Subnet"),
    ("255.255.255.255  (all, limited broadcast)", "255.255.255.255  (ทั้งหมด)"),
    ("Wait:", "รอ:"),
    ("Range", "ช่วงหมายเลข"),
    ("🔍 Who-Is", "🔍 ค้นหา (Who-Is)"),
    ("Who-Is sent, waiting for I-Am ...", "ส่ง Who-Is แล้ว กำลังรออุปกรณ์ตอบ ..."),
    ("Add by IP:", "เพิ่มด้วย IP:"),
    ("IP or IP:port of a BACnet/IP device", "IP หรือ IP:port ของอุปกรณ์ BACnet/IP"),
    ("Reading device object ...", "กำลังอ่านข้อมูลอุปกรณ์ ..."),
    ("Devices", "อุปกรณ์"),
    ("Searching", "กำลังค้นหา"),
    ("No devices", "ยังไม่มีอุปกรณ์"),
    ("Press Who-Is or add a device by IP", "กดค้นหา หรือเพิ่มอุปกรณ์ด้วย IP"),
    ("Instance", "หมายเลข"),
    ("Name / Address", "ชื่อ / ที่อยู่"),
    ("Reading object list ...", "กำลังอ่านรายการ object ..."),
    ("Index", "ลำดับ (Index)"),
    ("Read", "อ่าน"),
    ("Reading property ...", "กำลังอ่าน property ..."),
    ("ReadProperty OK", "อ่าน property สำเร็จ"),
    ("Result:", "ผลลัพธ์:"),
    ("📋 Read objects", "📋 อ่านรายการ object"),
    ("Or double-click a device", "หรือดับเบิลคลิกที่อุปกรณ์"),
    ("⟳ Refresh", "⟳ อ่านค่าใหม่"),
    ("Filter:", "กรอง:"),
    ("No objects loaded", "ยังไม่มีรายการ object"),
    ("Double-click a device to read its object list", "ดับเบิลคลิกที่อุปกรณ์เพื่ออ่านรายการ object"),
    ("Units", "หน่วย"),
    ("BACnet engine is not running", "ระบบ BACnet ยังไม่ทำงาน"),
    ("Timeout — no response", "อุปกรณ์ไม่ตอบภายในเวลาที่ตั้ง"),
    ("Python 3.10 or newer was not found — install it from python.org first", "ไม่พบ Python 3.10 ขึ้นไป ติดตั้งจาก python.org ก่อน"),
    ("BAC0 is not installed — press \"Install BAC0\"", "ยังไม่ได้ติดตั้ง BAC0 กดปุ่ม \"ติดตั้ง BAC0\""),
    ("BAC0 does not answer", "BAC0 ไม่ตอบ"),
    ("BAC0 stopped unexpectedly", "BAC0 หยุดทำงานเอง"),
    ("BAC0 is not running", "BAC0 ยังไม่ทำงาน"),
    // OPC UA
    ("Browse the address space, watch and write values", "ดูโครงสร้างของ server เฝ้าดูและเขียนค่า"),
    ("Enter the server endpoint URL and press Connect", "ใส่ Endpoint URL ของ server แล้วกดเชื่อมต่อ"),
    ("Get Endpoints", "ดูแบบที่ server รองรับ"),
    ("Requesting endpoints ...", "กำลังถาม server ..."),
    ("Security:", "ความปลอดภัย:"),
    ("User / password", "ชื่อผู้ใช้ / รหัสผ่าน"),
    ("🔗 Connect", "🔗 เชื่อมต่อ"),
    ("Address space", "โครงสร้างของ server"),
    ("Reload tree", "โหลดโครงสร้างใหม่"),
    ("(empty)", "(ว่าง)"),
    ("Attributes", "Attribute"),
    ("➕ Add to watch", "➕ เพิ่มในรายการเฝ้าดู"),
    ("Watch list", "รายการเฝ้าดู"),
    ("e.g. ns=2;s=Channel1.Device1.Tag1 or ns=3;i=1001", "เช่น ns=2;s=Channel1.Device1.Tag1 หรือ ns=3;i=1001"),
    ("Read every", "อ่านทุก"),
    ("Read now", "อ่านตอนนี้"),
    ("Watch list is empty", "รายการเฝ้าดูว่าง"),
    ("Double-click a variable in the tree, or type a NodeId and press Add", "ดับเบิลคลิกตัวแปรในโครงสร้าง หรือพิมพ์ NodeId แล้วกดเพิ่ม"),
    ("Source time", "เวลาของค่า"),
    ("Connected to OPC UA server", "เชื่อมต่อ OPC UA server แล้ว"),
    ("Disconnected from OPC UA server", "ตัดการเชื่อมต่อ OPC UA server แล้ว"),
    ("Connection failed", "เชื่อมต่อไม่สำเร็จ"),
    ("Connection timeout", "เชื่อมต่อไม่สำเร็จ server ไม่ตอบภายในเวลาที่ตั้ง"),
    // SNMP
    ("SNMP v1 / v2c — Get, Get Next, Walk, Set", "SNMP v1 / v2c: Get, Get Next, Walk, Set"),
    ("Agent IP:", "IP อุปกรณ์:"),
    ("Port:", "พอร์ต:"),
    ("Version:", "เวอร์ชัน:"),
    ("Presets", "OID ที่ใช้บ่อย"),
    ("Max:", "สูงสุด:"),
    ("⟳ Refresh values", "⟳ อ่านค่าใหม่"),
    ("Remove selected", "ลบแถวที่เลือก"),
    ("No values yet", "ยังไม่มีค่า"),
    ("Enter the agent IP and an OID, then press Get or Walk", "ใส่ IP อุปกรณ์และ OID แล้วกด Get หรือ Walk"),
    ("Enter the agent IP and an OID, then press Get / Get Next / Walk", "ใส่ IP อุปกรณ์และ OID แล้วกด Get, Get Next หรือ Walk"),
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
    ("Failed (run as Administrator): {}", "ไม่สำเร็จ (ต้องเปิดแบบ Administrator): {}"),
    ("Failed: {}", "ไม่สำเร็จ: {}"),
    ("Also set: {} — kept, unless you clear both fields", "ตั้งไว้ด้วย: {} จะเก็บไว้ เว้นแต่ลบทั้งสองช่อง"),
    // Modbus Poll
    ("No connection: {}", "ไม่ได้เชื่อมต่อ: {}"),
    ("Connected: {} — response {} ms", "เชื่อมต่อแล้ว: {} ตอบใน {} ms"),
    ("Reads {} (sent as address {})", "อ่าน {} (ส่งเป็น address {})"),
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
    ("UDP 47808 is in use by another program — using port {}; broadcast I-Am replies may be missed", "มีโปรแกรมอื่นใช้ UDP 47808 อยู่ จึงใช้พอร์ต {} แทน อาจไม่ได้รับคำตอบ I-Am แบบ broadcast"),
    ("UDP {} is in use by another program — close it to use BAC0", "มีโปรแกรมอื่นใช้ UDP {} อยู่ ปิดโปรแกรมนั้นก่อนใช้ BAC0"),
    ("Cannot install BAC0: {}", "ติดตั้ง BAC0 ไม่ได้: {}"),
    ("Cannot start BAC0: {}", "เปิด BAC0 ไม่ได้: {}"),
    ("BACnet engine: {}", "ระบบ BACnet ที่ใช้: {}"),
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
    ("Local UDP port: {}", "พอร์ต UDP ของเครื่องนี้: {}"),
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
    "Baud rate:", "Data bits:", "Parity:", "Stop bits:", "Broadcast:", "ReadProperty:", "Property ID", "Endpoint URL:", "NodeId:",
    "Community:", "OID:", "Get", "Get Next", "🚶 Walk",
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
            for call in ["tr(", "primary_button(ui, ", "Success, ", "Info, ", "RichText::new(", "ui.label(", "ui.button(", "ui.strong(", "ui.weak(", "on_hover_text("] {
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
        let built = ["Up", "Failed (run as Administrator): {}", "Failed: {}", "Agent error: {}", "Connect", "Version {}",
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
}
