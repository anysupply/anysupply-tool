# ANYSUPPLY Tool (Rust)

โปรแกรมรวมเครื่องมือ เลือกได้จากรายการด้านซ้าย ทุกเครื่องมือใช้จากบนลงล่าง: กรอกข้อ 1, ข้อ 2 แล้วค่าจะขึ้นด้านล่าง
ค่าที่ไม่ค่อยได้ตั้งอยู่ในปุ่ม **⚙ More settings** และแต่ละหน้ามีปุ่ม **How to use**

## ดาวน์โหลด

[Releases](https://github.com/anysupply/anysupply-tool/releases/latest)

| ไฟล์ | เครื่อง |
|---|---|
| `anysupply-tool-x64.exe` | Windows (Intel/AMD) |
| `anysupply-tool-arm64.exe` | Windows ARM |
| `anysupply-tool-macos-arm64.zip` | macOS 11+ (Apple Silicon) |

## เครื่องมือ

| เครื่องมือ | ทำอะไร |
|---|---|
| IP Changer (TCP/IPv4) | เปลี่ยน IP / Subnet mask / Gateway / DNS เหมือนหน้าต่าง IPv4 Properties ของ Windows |
| Modbus Poll | Modbus master สำหรับทดสอบอุปกรณ์ (RTU, Modbus TCP/IP, RTU over TCP/IP) |
| BACnet/IP Explorer | ค้นหาอุปกรณ์ (Who-Is) อ่าน object list / present value / property ใดก็ได้ และเขียนค่า/สั่งงาน point |
| OPC UA Client | เชื่อมต่อ OPC UA server, browse tree, อ่าน attribute และค่าแบบ watch list และเขียนค่า |
| SNMP Browser | SNMP v1 / v2c: Get, Get Next, Walk |

## BACnet/IP Explorer

- **Find devices** (Who-Is): broadcast ไปที่ `255.255.255.255` (หรือ broadcast ของ subnet เช่น `192.168.1.255`) แล้วรอ I-Am ตามเวลาที่ตั้ง
- **Or enter the IP of a device**: เพิ่มอุปกรณ์ด้วย IP ตรง ๆ (ใช้ device instance 4194303 แบบ wildcard)
- ดับเบิลคลิกอุปกรณ์เพื่ออ่าน object list พร้อมชื่อ, Present Value, Units, Status flags (ใช้ ReadPropertyMultiple ถ้าอุปกรณ์รองรับ ไม่งั้นใช้ ReadProperty)
- รองรับอุปกรณ์หลัง BACnet router (MS/TP) ผ่าน SNET/DNET
- **More → Read any property**: ReadProperty อ่าน property ใดก็ได้ ระบุ index ได้
- ดับเบิลคลิก object หรือกด ✏ Write... เพื่อเขียน present-value ที่ priority 1–16 (ค่าเริ่มต้น 8) และกด Release เพื่อคืน priority (เขียน NULL)
- ใช้ UDP 47808 — ต้องปิดโปรแกรม BACnet อื่นที่ใช้พอร์ตนี้ก่อน

### BAC0 (Python)

- หน้านี้ใช้ library [BAC0](https://github.com/ChristianTremblay/BAC0) คุยกับอุปกรณ์ — รองรับ segmentation และถาม router เพื่อค้นหาอุปกรณ์ใน network หลัง router ให้เอง
- BAC0 และ Python ([python-build-standalone](https://github.com/astral-sh/python-build-standalone)) รวมอยู่ในไฟล์โปรแกรมแล้ว — ไม่ต้องติดตั้งหรือดาวน์โหลดเพิ่ม และไม่ยุ่งกับ Python ของเครื่อง
- เปิดครั้งแรกโปรแกรมจะแตกไฟล์ไว้ที่ Windows: `%USERPROFILE%\.anysupply-tool\bac0-python`, macOS: `~/Library/Application Support/ANYSUPPLY Tool/bac0-python`
- ในโฟลเดอร์นี้มีสัญญาอนุญาตของ Python, BAC0 (LGPL-3.0) และ library อื่นที่ใช้ — BAC0 เป็น source แก้หรือเปลี่ยนรุ่นได้ใน `site-packages`
- BAC0 ใช้ network interface ที่ไปถึง Broadcast / IP ที่ระบุ — ถ้ามีหลาย interface ให้เลือกจากช่อง **Network**

## OPC UA Client

- ใส่ที่อยู่ของ server เช่น `opc.tcp://192.168.1.10:4840` → **Connect** (ถ้า server ต้องใช้ security ให้เปิด **⚙ More settings** → **Get Endpoints** แล้วเลือก)
- รองรับ Anonymous และ User/Password, Security None / Sign / SignAndEncrypt
  (โหมด secure จะสร้าง client certificate ไว้ที่ `%LOCALAPPDATA%\ANYSUPPLY Tool\pki` และ trust server certificate อัตโนมัติ)
- Browse tree ทางซ้าย: คลิกเพื่อดู attributes, ดับเบิลคลิกตัวแปรเพื่อเพิ่มเข้า watch list
- Watch list อ่านค่าทุก ๆ N ms (Value, Type, Status, Source time) หรือพิมพ์ NodeId เองที่ **More → Add by NodeId** เช่น `ns=2;s=Channel1.Device1.Tag1`
- ดับเบิลคลิกค่าใน Watch list หรือกด ✏ Write... เพื่อเขียนค่า (ชนิดพื้นฐาน ไม่รวม array และ structure)

## SNMP Browser

- ใส่ IP และ community เลือกสิ่งที่จะอ่าน แล้วกด **Read** — อ่านค่าเดียวหรือทั้งกลุ่มให้เองตาม OID (Get / Get Next / Walk อยู่ในปุ่ม **More**, v2c ใช้ GetBulk)
- มี preset OID ที่ใช้บ่อย (system, ifTable, host resources, UPS-MIB)
- Auto refresh อ่านค่าของทุก OID ในตารางซ้ำตามเวลาที่ตั้ง, Copy CSV ได้
- ✏ Write... เขียนค่าด้วย SNMP Set โดยใช้ community สำหรับเขียนแยกจากที่ใช้อ่าน

## Modbus Poll

1. **Connect to the device** — เลือก TCP/IP, Serial (RS-485) หรือ RTU over TCP แล้วใส่ IP หรือพอร์ต Serial
2. **Choose what to read** — Slave ID, ชนิดข้อมูล (Function 01/02/03/04), Address แรก และจำนวน แก้แล้วใช้ทันที

- **⚙ More settings** → timeout, เว้นระหว่างการอ่าน, data bits, stop bits, Read every (scan rate), First address is 1
- **More** → Write Single Coil (05), Write Single Register (06), Write Multiple Coils (15), Write Multiple Registers (16), Communication Traffic (ดู Tx/Rx เป็น hex), Reset Counters
- **Show as** → Signed, Unsigned, Hex, Binary, Long AB CD / CD AB, Float AB CD / CD AB

เลือก **Function** แล้วใส่ **Address** เป็นเลขสั้น ๆ ได้เลย เช่น Function 01 + `2` = coil ตัวที่ 2 (`modbus:2` ใน Niagara), Function 03 + `1` = `40001`
หรือใส่เลขเต็ม โปรแกรมเลือก Function ให้เอง: `40001` = Holding Register ตัวแรก, `30001` = Input Register, `10001` = Discrete Input, `00001` หรือ `modbus:1` = Coil
ถ้าคู่มืออุปกรณ์นับ address จาก 0 ให้ปิด **First address is 1** ใน **⚙ More settings**

คลิกที่ค่าในตาราง (Coils หรือ Holding Registers) เพื่อเขียนค่าได้ทันที
บรรทัดล่างสุดแสดงสถานะการเชื่อมต่อ เวลาตอบ จำนวนครั้งที่อ่านและที่ไม่สำเร็จ และข้อความ error เช่น Timeout Error / Illegal Data Address

## ภาษาและวิธีใช้งาน

- เลือกภาษาที่ปุ่ม **EN / ไทย** มุมขวาบน (ครั้งแรกใช้ภาษาไทยถ้า Windows ตั้งภูมิภาคเป็นไทย) — โปรแกรมจำค่าไว้ใน `language.txt` ข้าง `theme.txt`
- ชื่อเฉพาะของ protocol (เช่น Slave ID, Function, NodeId, OID) และข้อความจากระบบหรืออุปกรณ์แสดงเป็นภาษาอังกฤษ
- ปุ่ม **How to use** ในแต่ละหน้า หรือเมนู **Help** มีวิธีใช้งานของแต่ละเครื่องมือ
- สำหรับแก้โค้ด: คำแปลอยู่ใน `src/i18n.rs`, คู่มืออยู่ใน `src/help/en.txt` และ `th.txt` — `cargo test` ตรวจว่าแปลครบ

## ธีม (สว่าง / มืด)

- เลือกได้ 3 แบบ: **System** (ตาม Windows), **Light**, **Dark** — จากปุ่มที่มุมล่างซ้าย
- `Ctrl+Shift+L` สลับสว่าง/มืดเร็ว ๆ
- โปรแกรมจำค่าไว้ใน `%APPDATA%\ANYSUPPLY Tool\theme.txt`

## อัปเดตโปรแกรม

- ตอนเปิด โปรแกรมถาม GitHub Releases ของ repo ที่ตั้งใน `Cargo.toml` (`repository`) ว่ามีเวอร์ชันใหม่ไหม ถ้ามีจะขึ้นหน้าต่างบอกเวอร์ชันและรายละเอียด:
  - **Update** — ดาวน์โหลดและติดตั้ง
  - **Remind me later** — แจ้งอีกครั้งเมื่อเปิดโปรแกรมครั้งถัดไป
  - **Cancel** — ไม่แจ้งเวอร์ชันนี้อีก จนกว่าจะมีเวอร์ชันใหม่กว่า
- อัปเดตเองได้ทุกเมื่อจากปุ่ม **Update to v…** ที่มุมล่างซ้าย หรือ **Help → Check for updates…**
- ติดตั้งเสร็จแล้วกด **Restart now** — โปรแกรมตรวจ SHA-256 ก่อนแทนที่ตัวเดิม
- repo ต้องเป็น public และโฟลเดอร์ที่วางโปรแกรมต้องเขียนได้
- เวอร์ชันก่อน 0.3.0 ไม่มีระบบนี้ ต้องลง 0.3.0 เองครั้งแรก

ออกเวอร์ชันใหม่ (บน macOS, ต้องมี `cargo-xwin` และ `gh` ที่ login แล้ว):

1. เพิ่มเลข `version` ใน `Cargo.toml` แล้วรัน `cargo update -p anysupply-tool`
2. `./release.sh` — build ไฟล์ทั้งหมดลง `dist/`, จากนั้น commit และ `git push` เพื่อให้ tag ของ release ตรงกับโค้ด
3. `./release.sh --publish "รายละเอียดเวอร์ชัน"` — build แล้วอัปโหลดขึ้น GitHub Releases

ตอน build ครั้งแรก `build.rs` จะดาวน์โหลด Python และ BAC0 (ประมาณ 25 MB ตรวจ SHA-256) เก็บไว้ที่ `target/bac0-python` แล้วรวมเข้าในไฟล์โปรแกรม — เปลี่ยนรุ่นได้ที่ต้นไฟล์ `build.rs`

## Build บน macOS

```sh
./build-macos.sh
```

ได้ `dist/ANYSUPPLY Tool.app` — IP Changer บน macOS ใช้ `networksetup` และถามรหัสผ่านผู้ดูแลเครื่องตอนกด Apply
ค่าต่าง ๆ เก็บที่ `~/Library/Application Support/ANYSUPPLY Tool`

## Build บน Windows

```powershell
cargo build --release
```

ไฟล์โปรแกรม: `target\release\anysupply-tool.exe` (ARM64 — ใช้ได้เฉพาะเครื่อง Windows ARM)

สำหรับเครื่อง Windows ทั่วไป (Intel/AMD 64-bit):

```powershell
cargo build --release --target x86_64-pc-windows-msvc
```

ไฟล์: `target\x86_64-pc-windows-msvc\release\anysupply-tool.exe` — ไฟล์เดียว ไม่ต้องติดตั้ง VC++ Redistributable
(`.cargo\config.toml` ตั้ง static CRT ไว้แล้ว)

```powershell
cargo test
```

ทดสอบ protocol และทดสอบเชื่อมต่อกับ Modbus TCP slave จำลอง, SNMP agent จำลอง, BACnet device จำลอง
และ OPC UA server จริง (async-opcua) ที่รันในเครื่อง

## หมายเหตุ

- IP Changer บน Windows ขอสิทธิ์ Administrator แค่ครั้งแรก (ปุ่ม **Allow once** หรือตอนกด Apply ครั้งแรก) หลังจากนั้นไม่ถามอีก แม้อัปเดตโปรแกรม
  - ตอนอนุญาต โปรแกรมวางตัวช่วยไว้ที่ `C:\Program Files\ANYSUPPLY Tool` และสร้าง scheduled task `ANYSUPPLY Tool IP Helper v1 <SID>` ซึ่งรันเป็น SYSTEM และทำได้อย่างเดียวคือตั้งค่า IPv4 / DNS ตัวหน้าต่างโปรแกรมเองไม่ได้รันแบบ Administrator
  - สิทธิ์ให้เฉพาะผู้ใช้ Windows ที่กดอนุญาต แต่โปรแกรมอื่นที่รันด้วยผู้ใช้คนเดียวกันก็สั่งเปลี่ยน IP ผ่าน task นี้ได้
  - ยกเลิกสิทธิ์ (PowerShell แบบ Administrator): `Unregister-ScheduledTask -TaskName 'ANYSUPPLY Tool IP Helper*'` แล้วลบโฟลเดอร์ `C:\Program Files\ANYSUPPLY Tool`
- ภายใน IP Changer ใช้ `netsh interface ipv4 ...`
