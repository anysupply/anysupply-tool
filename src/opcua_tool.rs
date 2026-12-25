// OPC UA Client: connect (None / Sign / SignAndEncrypt, anonymous or user/password),
// browse the address space, read node attributes, poll a watch list and write values.

use crate::i18n::{tr, trm};
use crate::ui_util::{self, field, fields, number, switch};
use crate::write_box::{invalid, parse, parse_bool, parse_float, WriteBox};
use eframe::egui;
use opcua::client::{ClientBuilder, IdentityToken, Password, Session};
use opcua::types::{
    AttributeId, BrowseDescription, BrowseDirection, BrowseResultMask, DataValue, DateTime, EndpointDescription,
    LocalizedText, MessageSecurityMode, NodeClass, NodeId, NumericRange, ObjectId, QualifiedName, ReadValueId, ReferenceTypeId,
    StatusCode, TimestampsToReturn, Variant, WriteValue,
};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const POLICY_NONE: &str = "http://opcfoundation.org/UA/SecurityPolicy#None";

#[derive(Clone, Debug, PartialEq)]
pub struct EndpointChoice {
    pub policy_uri: String,
    pub mode: MessageSecurityMode,
}

impl EndpointChoice {
    pub fn none() -> Self {
        EndpointChoice { policy_uri: POLICY_NONE.into(), mode: MessageSecurityMode::None }
    }
    pub fn label(&self) -> String {
        let policy = self.policy_uri.rsplit('#').next().unwrap_or(&self.policy_uri);
        format!("{policy} — {:?}", self.mode)
    }
}

#[derive(Clone, Debug)]
pub struct ConnCfg {
    pub url: String,
    pub endpoint: EndpointChoice,
    pub user: Option<(String, String)>,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub struct Child {
    pub node_id: NodeId,
    pub name: String,
    pub class: NodeClass,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ValueText {
    pub value: String,
    pub vtype: String,
    pub status: String,
    pub time: String,
}

pub enum Cmd {
    Endpoints(String),
    Connect(ConnCfg),
    Disconnect,
    Browse(NodeId),
    Read(Vec<NodeId>),
    Attributes(NodeId),
    /// Reads the value and its type for the write dialog.
    Point(NodeId),
    Write(NodeId, String),
}

pub enum Evt {
    Endpoints(Result<Vec<EndpointChoice>, String>),
    Connected(String),
    Disconnected(Option<String>),
    Browsed(NodeId, Result<Vec<Child>, String>),
    Values(Result<Vec<(NodeId, ValueText)>, String>),
    Attributes(NodeId, Result<Vec<(String, String)>, String>),
    Point(NodeId, Result<ValueText, String>),
    Written(NodeId, Result<(), String>),
}

fn pki_dir() -> std::path::PathBuf {
    crate::ui_util::data_dir("LOCALAPPDATA").unwrap_or_else(|| std::env::temp_dir().join("ANYSUPPLY Tool")).join("pki")
}

fn make_client(secure: bool, timeout: Duration) -> Result<opcua::client::Client, String> {
    ClientBuilder::new()
        .application_name("ANYSUPPLY Tool")
        .application_uri("urn:anysupply-tool")
        .product_uri("urn:anysupply-tool")
        .pki_dir(pki_dir())
        .create_sample_keypair(secure)
        .trust_server_certs(true)
        .verify_server_certs(false)
        .session_retry_limit(2)
        .session_retry_initial(Duration::from_millis(500))
        .request_timeout(timeout)
        .session_timeout(60_000)
        .client()
        .map_err(|e| e.join("; "))
}

/// Text for a single (scalar) variant; the library's Display falls back to Debug for some types.
fn variant_text(v: &Variant) -> String {
    match v {
        Variant::Empty => String::new(),
        Variant::LocalizedText(t) => t.text.as_ref().to_string(),
        Variant::QualifiedName(q) => q.to_string(),
        Variant::StatusCode(s) => s.to_string(),
        Variant::ByteString(b) => {
            b.value.as_ref().map(|v| v.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")).unwrap_or_default()
        }
        Variant::XmlElement(x) => x.to_string(),
        Variant::ExtensionObject(_) => "<structure>".into(),
        Variant::Array(a) => {
            let items: Vec<String> = a.values.iter().take(50).map(variant_text).collect();
            let more = if a.values.len() > 50 { format!(", … ({} items)", a.values.len()) } else { String::new() };
            format!("[{}{more}]", items.join(", "))
        }
        v => v.to_string(),
    }
}

pub fn format_value(dv: &DataValue) -> ValueText {
    let value = dv.value.as_ref().map(variant_text).unwrap_or_default();
    let vtype = match &dv.value {
        None => String::new(),
        Some(Variant::Array(a)) => format!("{}[]", a.value_type),
        Some(v) => v.scalar_type_id().map(|t| t.to_string()).unwrap_or_else(|| format!("{:?}", v.type_id())),
    };
    let status = dv.status.map(|s| s.to_string()).unwrap_or_else(|| "Good".into());
    let time = dv
        .source_timestamp
        .or(dv.server_timestamp)
        .map(|t| t.as_chrono().with_timezone(&chrono_local()).format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        .unwrap_or_default();
    ValueText { value, vtype, status, time }
}

fn chrono_local() -> chrono::Local {
    chrono::Local
}

struct Conn {
    session: Arc<Session>,
    handle: tokio::task::JoinHandle<StatusCode>,
    _client: opcua::client::Client,
}

async fn connect(cfg: &ConnCfg) -> Result<(Conn, String), String> {
    let secure = cfg.endpoint.policy_uri != POLICY_NONE;
    let client = make_client(secure, cfg.timeout)?;
    let endpoints = client
        .get_server_endpoints_from_url(cfg.url.trim())
        .await
        .map_err(|e| format!("GetEndpoints failed: {e}"))?;
    let mut ep: EndpointDescription = endpoints
        .iter()
        .find(|e| e.security_policy_uri.as_ref() == cfg.endpoint.policy_uri && e.security_mode == cfg.endpoint.mode)
        .cloned()
        .ok_or_else(|| format!("Server has no endpoint {} (use Get Endpoints)", cfg.endpoint.label()))?;
    // Servers often advertise a host name we cannot resolve; keep the URL the user typed.
    ep.endpoint_url = cfg.url.trim().into();
    let identity = match &cfg.user {
        Some((u, p)) => IdentityToken::UserName(u.clone(), Password::new(p.clone())),
        None => IdentityToken::Anonymous,
    };
    let mut client = client;
    let (session, event_loop) = client.connect_to_endpoint_directly(ep, identity).map_err(|e| e.to_string())?;
    let mut handle = event_loop.spawn();
    tokio::select! {
        ok = session.wait_for_connection() => {
            if !ok {
                handle.abort();
                return Err("Connection failed".into());
            }
        }
        r = &mut handle => {
            return Err(match r {
                Ok(s) => format!("Connection failed: {s}"),
                Err(e) => format!("Connection failed: {e}"),
            });
        }
        _ = tokio::time::sleep(cfg.timeout.max(Duration::from_secs(5)) * 3) => {
            handle.abort();
            return Err("Connection timeout".into());
        }
    }
    let info = format!("{} [{}]", cfg.url.trim(), cfg.endpoint.label());
    Ok((Conn { session, handle, _client: client }, info))
}

async fn browse(s: &Session, node: &NodeId) -> Result<Vec<Child>, String> {
    let desc = BrowseDescription {
        node_id: node.clone(),
        browse_direction: BrowseDirection::Forward,
        reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
        include_subtypes: true,
        node_class_mask: 0,
        result_mask: BrowseResultMask::All as u32,
    };
    let mut results = s.browse(&[desc], 1000, None).await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    loop {
        let Some(r) = results.pop() else { break };
        if !r.status_code.is_good() {
            return Err(r.status_code.to_string());
        }
        for rd in r.references.unwrap_or_default() {
            if rd.node_id.server_index != 0 || !seen.insert(rd.node_id.node_id.clone()) {
                continue;
            }
            let name = rd.display_name.text.as_ref().to_string();
            let name = if name.is_empty() { rd.browse_name.name.as_ref().to_string() } else { name };
            out.push(Child { node_id: rd.node_id.node_id, name, class: rd.node_class });
        }
        if r.continuation_point.is_null() {
            break;
        }
        results = s.browse_next(false, &[r.continuation_point]).await.map_err(|e| e.to_string())?;
    }
    Ok(out)
}

fn read_id(node: &NodeId, attr: AttributeId) -> ReadValueId {
    ReadValueId {
        node_id: node.clone(),
        attribute_id: attr as u32,
        index_range: NumericRange::None,
        data_encoding: QualifiedName::null(),
    }
}

async fn read_values(s: &Session, nodes: &[NodeId]) -> Result<Vec<(NodeId, ValueText)>, String> {
    let mut out = Vec::with_capacity(nodes.len());
    for chunk in nodes.chunks(200) {
        let ids: Vec<ReadValueId> = chunk.iter().map(|n| read_id(n, AttributeId::Value)).collect();
        let r = s.read(&ids, TimestampsToReturn::Both, 0.0).await.map_err(|e| e.to_string())?;
        for (n, dv) in chunk.iter().zip(r.iter()) {
            out.push((n.clone(), format_value(dv)));
        }
    }
    Ok(out)
}

/// The value of a node with the name of the type to write, also when there is no value yet.
async fn read_point(s: &Session, node: &NodeId) -> Result<(ValueText, Option<Variant>), String> {
    let ids = [read_id(node, AttributeId::Value), read_id(node, AttributeId::DataType)];
    let mut r = s.read(&ids, TimestampsToReturn::Both, 0.0).await.map_err(|e| e.to_string())?.into_iter();
    let (Some(value), Some(dtype)) = (r.next(), r.next()) else { return Err("The server sent no value".into()) };
    let mut text = format_value(&value);
    if matches!(value.value, None | Some(Variant::Empty)) {
        text.vtype = match &dtype.value {
            Some(Variant::NodeId(id)) => data_type_name(id),
            _ => return Err(text.status),
        };
    }
    Ok((text, value.value))
}

const NOT_WRITABLE: &str = "Values of this type cannot be written with this tool";

/// The value to write for what the user typed; servers only accept the exact type.
fn variant_from_text(vtype: &str, current: Option<&Variant>, text: &str) -> Result<Variant, String> {
    Ok(match vtype {
        "Boolean" => parse_bool(text, vtype)?.into(),
        "SByte" => parse::<i8>(text, vtype)?.into(),
        "Byte" => parse::<u8>(text, vtype)?.into(),
        "Int16" => parse::<i16>(text, vtype)?.into(),
        "UInt16" => parse::<u16>(text, vtype)?.into(),
        "Int32" | "Enumeration" => parse::<i32>(text, vtype)?.into(),
        "UInt32" => parse::<u32>(text, vtype)?.into(),
        "Int64" => parse::<i64>(text, vtype)?.into(),
        "UInt64" => parse::<u64>(text, vtype)?.into(),
        "Float" => parse_float::<f32>(text, vtype)?.into(),
        "Double" => parse_float::<f64>(text, vtype)?.into(),
        "String" => Variant::from(text),
        "LocalizedText" => {
            let mut t = LocalizedText::from(text);
            if let Some(Variant::LocalizedText(old)) = current {
                t.locale = old.locale.clone();
            }
            t.into()
        }
        "DateTime" => DateTime::parse_from_rfc3339(text.trim()).map_err(|_| invalid(text, vtype))?.into(),
        _ => return Err(NOT_WRITABLE.into()),
    })
}

async fn write_value(s: &Session, node: &NodeId, text: &str) -> Result<(), String> {
    let (now, current) = read_point(s, node).await?;
    let value = variant_from_text(&now.vtype, current.as_ref(), text)?;
    let w = WriteValue {
        node_id: node.clone(),
        attribute_id: AttributeId::Value as u32,
        index_range: NumericRange::None,
        // Many servers refuse a status or timestamps sent with the value.
        value: DataValue::value_only(value),
    };
    match s.write(&[w]).await.map_err(|e| e.to_string())?.first() {
        Some(r) if r.is_good() => Ok(()),
        Some(r) => Err(r.to_string()),
        None => Err("The server sent no value".into()),
    }
}

async fn read_attributes(s: &Session, node: &NodeId) -> Result<Vec<(String, String)>, String> {
    let attrs = [
        ("NodeId", AttributeId::NodeId),
        ("NodeClass", AttributeId::NodeClass),
        ("BrowseName", AttributeId::BrowseName),
        ("DisplayName", AttributeId::DisplayName),
        ("Description", AttributeId::Description),
        ("DataType", AttributeId::DataType),
        ("ValueRank", AttributeId::ValueRank),
        ("AccessLevel", AttributeId::AccessLevel),
        ("MinimumSamplingInterval", AttributeId::MinimumSamplingInterval),
        ("Value", AttributeId::Value),
    ];
    let ids: Vec<ReadValueId> = attrs.iter().map(|(_, a)| read_id(node, *a)).collect();
    let r = s.read(&ids, TimestampsToReturn::Both, 0.0).await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for ((name, attr), dv) in attrs.iter().zip(r.iter()) {
        if dv.status.is_some_and(|s| s == StatusCode::BadAttributeIdInvalid) {
            continue;
        }
        let v = format_value(dv);
        let text = match (attr, &dv.value) {
            (AttributeId::NodeClass, Some(Variant::Int32(c))) => match NodeClass::try_from(*c) {
                Ok(nc) => format!("{nc:?}"),
                Err(_) => c.to_string(),
            },
            (AttributeId::DataType, Some(Variant::NodeId(id))) => data_type_name(id),
            (AttributeId::AccessLevel, Some(Variant::Byte(b))) => {
                let mut f = Vec::new();
                if b & 1 != 0 {
                    f.push("Read");
                }
                if b & 2 != 0 {
                    f.push("Write");
                }
                if b & 4 != 0 {
                    f.push("History");
                }
                format!("{} ({b})", f.join(" + "))
            }
            (AttributeId::Value, _) => format!("{}   ({}, {}, {})", v.value, v.vtype, v.status, v.time),
            _ if dv.status.is_some_and(|s| !s.is_good()) => v.status,
            _ => v.value,
        };
        out.push((name.to_string(), text));
    }
    Ok(out)
}

pub fn data_type_name(id: &NodeId) -> String {
    let names = [
        (1, "Boolean"),
        (2, "SByte"),
        (3, "Byte"),
        (4, "Int16"),
        (5, "UInt16"),
        (6, "Int32"),
        (7, "UInt32"),
        (8, "Int64"),
        (9, "UInt64"),
        (10, "Float"),
        (11, "Double"),
        (12, "String"),
        (13, "DateTime"),
        (14, "Guid"),
        (15, "ByteString"),
        (17, "NodeId"),
        (19, "StatusCode"),
        (20, "QualifiedName"),
        (21, "LocalizedText"),
        (22, "Structure"),
        (24, "BaseDataType"),
        (26, "Number"),
        (27, "Integer"),
        (28, "UInteger"),
        (29, "Enumeration"),
    ];
    if id.namespace == 0 {
        if let opcua::types::Identifier::Numeric(n) = id.identifier {
            if let Some((_, s)) = names.iter().find(|(k, _)| *k == n) {
                return s.to_string();
            }
        }
    }
    id.to_string()
}

async fn get_endpoints(url: &str) -> Result<Vec<EndpointChoice>, String> {
    let client = make_client(false, Duration::from_secs(5))?;
    let eps = client.get_server_endpoints_from_url(url.trim()).await.map_err(|e| e.to_string())?;
    let mut out: Vec<EndpointChoice> = Vec::new();
    for e in eps {
        let c = EndpointChoice { policy_uri: e.security_policy_uri.as_ref().to_string(), mode: e.security_mode };
        if !out.contains(&c) {
            out.push(c);
        }
    }
    Ok(out)
}

enum Next {
    Cmd(Option<Cmd>),
    Ended(String),
}

async fn run(mut rx: UnboundedReceiver<Cmd>, tx: Sender<Evt>, ctx: egui::Context) {
    let send = |e: Evt| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    let mut conn: Option<Conn> = None;
    loop {
        let next = match conn.as_mut() {
            Some(c) => tokio::select! {
                cmd = rx.recv() => Next::Cmd(cmd),
                r = &mut c.handle => Next::Ended(match r { Ok(s) => s.to_string(), Err(e) => e.to_string() }),
            },
            None => Next::Cmd(rx.recv().await),
        };
        let cmd = match next {
            Next::Ended(reason) => {
                conn = None;
                send(Evt::Disconnected(Some(format!("Connection lost: {reason}"))));
                continue;
            }
            Next::Cmd(None) => break,
            Next::Cmd(Some(c)) => c,
        };
        match cmd {
            Cmd::Endpoints(url) => send(Evt::Endpoints(get_endpoints(&url).await)),
            Cmd::Connect(cfg) => {
                if let Some(c) = conn.take() {
                    let _ = c.session.disconnect().await;
                    c.handle.abort();
                }
                match connect(&cfg).await {
                    Ok((c, info)) => {
                        conn = Some(c);
                        send(Evt::Connected(info));
                    }
                    Err(e) => send(Evt::Disconnected(Some(e))),
                }
            }
            Cmd::Disconnect => {
                if let Some(c) = conn.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(3), c.session.disconnect()).await;
                    c.handle.abort();
                }
                send(Evt::Disconnected(None));
            }
            Cmd::Browse(node) => {
                let r = match &conn {
                    Some(c) => browse(&c.session, &node).await,
                    None => Err("Not connected".into()),
                };
                send(Evt::Browsed(node, r));
            }
            Cmd::Read(nodes) => {
                let r = match &conn {
                    Some(c) => read_values(&c.session, &nodes).await,
                    None => Err("Not connected".into()),
                };
                send(Evt::Values(r));
            }
            Cmd::Attributes(node) => {
                let r = match &conn {
                    Some(c) => read_attributes(&c.session, &node).await,
                    None => Err("Not connected".into()),
                };
                send(Evt::Attributes(node, r));
            }
            Cmd::Point(node) => {
                let r = match &conn {
                    Some(c) => read_point(&c.session, &node).await.map(|p| p.0),
                    None => Err("Not connected".into()),
                };
                send(Evt::Point(node, r));
            }
            Cmd::Write(node, text) => {
                let r = match &conn {
                    Some(c) => write_value(&c.session, &node, &text).await,
                    None => Err("Not connected".into()),
                };
                let ok = r.is_ok();
                send(Evt::Written(node.clone(), r));
                if let (true, Some(c)) = (ok, &conn) {
                    send(Evt::Point(node.clone(), read_point(&c.session, &node).await.map(|p| p.0)));
                }
            }
        }
    }
    if let Some(c) = conn {
        let _ = c.session.disconnect().await;
    }
}

/// Starts the OPC UA worker thread (owns a tokio runtime).
pub fn spawn(ctx: egui::Context) -> (UnboundedSender<Cmd>, Receiver<Evt>) {
    let (cmd_tx, cmd_rx) = unbounded_channel();
    let (evt_tx, evt_rx) = channel();
    std::thread::Builder::new()
        .name("opcua-worker".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
            match rt {
                Ok(rt) => rt.block_on(run(cmd_rx, evt_tx, ctx)),
                Err(e) => {
                    let _ = evt_tx.send(Evt::Disconnected(Some(format!("Cannot start runtime: {e}"))));
                }
            }
        })
        .expect("cannot start OPC UA thread");
    (cmd_tx, evt_rx)
}

/// Open "write a value" dialog.
struct WriteDlg {
    node: NodeId,
    name: String,
    now: Option<ValueText>,
    input: WriteBox,
}

struct WatchRow {
    node: NodeId,
    name: String,
    v: ValueText,
}

pub struct OpcUaTool {
    cmd: UnboundedSender<Cmd>,
    evt: Receiver<Evt>,
    url: String,
    endpoints: Vec<EndpointChoice>,
    endpoint: EndpointChoice,
    advanced: bool,
    use_user: bool,
    user: String,
    password: String,
    timeout_ms: u64,
    connected: Option<String>,
    connecting: bool,
    /// Arc so the tree can take a cheap snapshot every frame while it mutates self.
    children: HashMap<NodeId, Result<Arc<Vec<Child>>, String>>,
    pending: HashSet<NodeId>,
    selected: Option<NodeId>,
    attrs: Vec<(String, String)>,
    attrs_of: Option<NodeId>,
    add_node: String,
    watch: Vec<WatchRow>,
    watch_sel: Option<usize>,
    write: Option<WriteDlg>,
    auto: bool,
    auto_ms: u64,
    next_auto: Instant,
    reading: bool,
    status: String,
    is_err: bool,
    ctx: egui::Context,
}

impl OpcUaTool {
    pub fn new(ctx: egui::Context) -> Self {
        let (cmd, evt) = spawn(ctx.clone());
        OpcUaTool {
            cmd,
            evt,
            url: "opc.tcp://192.168.1.10:4840".into(),
            endpoints: vec![EndpointChoice::none()],
            endpoint: EndpointChoice::none(),
            advanced: false,
            use_user: false,
            user: String::new(),
            password: String::new(),
            timeout_ms: 5000,
            connected: None,
            connecting: false,
            children: HashMap::new(),
            pending: HashSet::new(),
            selected: None,
            attrs: Vec::new(),
            attrs_of: None,
            add_node: "ns=2;s=".into(),
            watch: Vec::new(),
            watch_sel: None,
            write: None,
            auto: true,
            auto_ms: 1000,
            next_auto: Instant::now(),
            reading: false,
            status: "Enter the address of the server and press Connect".into(),
            is_err: false,
            ctx: ctx.clone(),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.is_some()
    }

    fn set_status(&mut self, s: impl Into<String>, err: bool) {
        self.status = s.into();
        self.is_err = err;
    }

    fn process_events(&mut self) {
        while let Ok(e) = self.evt.try_recv() {
            match e {
                Evt::Endpoints(Ok(list)) => {
                    self.set_status(format!("Server offers {} endpoint(s)", list.len()), false);
                    if !list.contains(&self.endpoint) {
                        if let Some(first) = list.first() {
                            self.endpoint = list.iter().find(|e| e.mode == MessageSecurityMode::None).unwrap_or(first).clone();
                        }
                    }
                    self.endpoints = list;
                }
                Evt::Endpoints(Err(e)) => self.set_status(format!("GetEndpoints: {e}"), true),
                Evt::Connected(info) => {
                    ui_util::toast(&self.ctx, ui_util::ToastKind::Success, "Connected to OPC UA server");
                    self.connecting = false;
                    self.children.clear();
                    self.pending.clear();
                    self.set_status(format!("Connected to {info}"), false);
                    self.connected = Some(info);
                    self.request_browse(ObjectId::ObjectsFolder.into());
                    self.next_auto = Instant::now();
                }
                Evt::Disconnected(reason) => {
                    self.connecting = false;
                    self.reading = false;
                    self.connected = None;
                    self.pending.clear();
                    self.write = None;
                    match reason {
                        Some(r) => self.set_status(r, true),
                        None => {
                            ui_util::toast(&self.ctx, ui_util::ToastKind::Info, "Disconnected from OPC UA server");
                            self.set_status("Disconnected", false)
                        }
                    }
                }
                Evt::Browsed(node, r) => {
                    self.pending.remove(&node);
                    if let Err(e) = &r {
                        self.set_status(format!("Browse {node}: {e}"), true);
                    }
                    self.children.insert(node, r.map(Arc::new));
                }
                Evt::Values(r) => {
                    self.reading = false;
                    match r {
                        Ok(vals) => {
                            for (n, v) in vals {
                                for w in self.watch.iter_mut().filter(|w| w.node == n) {
                                    w.v = v.clone();
                                }
                            }
                        }
                        Err(e) => self.set_status(format!("Read: {e}"), true),
                    }
                }
                Evt::Attributes(node, r) => match r {
                    Ok(a) => {
                        self.attrs = a;
                        self.attrs_of = Some(node);
                    }
                    Err(e) => self.set_status(format!("Read attributes: {e}"), true),
                },
                Evt::Point(node, r) => match r {
                    Ok(v) => {
                        for w in self.watch.iter_mut().filter(|w| w.node == node) {
                            w.v = v.clone();
                        }
                        if let Some(w) = self.write.as_mut().filter(|w| w.node == node) {
                            if w.now.is_none() {
                                w.input.on = (v.vtype == "Boolean").then_some(v.value != "true");
                                w.input.text = v.value.clone();
                            }
                            w.now = Some(v);
                        }
                    }
                    Err(e) => {
                        if let Some(w) = self.write.as_mut().filter(|w| w.node == node) {
                            w.input.status = Some(Err(e.clone()));
                        }
                        self.set_status(format!("Read: {e}"), true);
                    }
                },
                Evt::Written(node, r) => {
                    match &r {
                        Ok(()) => self.set_status(format!("Written: {node}"), false),
                        Err(e) => self.set_status(format!("Cannot write {node}: {e}"), true),
                    }
                    if let Some(w) = self.write.as_mut().filter(|w| w.node == node) {
                        w.input.finish(r);
                    }
                }
            }
        }
    }

    fn request_browse(&mut self, node: NodeId) {
        if self.pending.insert(node.clone()) {
            let _ = self.cmd.send(Cmd::Browse(node));
        }
    }

    fn select(&mut self, node: &NodeId) {
        self.selected = Some(node.clone());
        let _ = self.cmd.send(Cmd::Attributes(node.clone()));
    }

    fn open_write(&mut self, node: NodeId, name: String) {
        let _ = self.cmd.send(Cmd::Point(node.clone()));
        self.write = Some(WriteDlg { node, name, now: None, input: WriteBox::default() });
    }

    fn write_window(&mut self, ctx: &egui::Context) {
        let connected = self.connected.is_some();
        let Some(w) = self.write.as_mut() else { return };
        let (mut open, mut send) = (true, false);
        egui::Window::new(tr("Write a value"))
            .id(egui::Id::new("opc_write"))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(430.0);
                egui::Grid::new("opc_write_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Name:"));
                    ui.strong(&w.name);
                    ui.end_row();
                    ui.label(tr("NodeId:"));
                    ui.add(egui::Label::new(w.node.to_string()).wrap());
                    ui.end_row();
                    let now = w.now.clone().unwrap_or_default();
                    ui.label(tr("Type:"));
                    ui.label(now.vtype);
                    ui.end_row();
                    ui.label(tr("Value now:"));
                    ui.add(egui::Label::new(now.value).wrap());
                    ui.end_row();
                    ui.label(tr("New value:"));
                    w.input.value_ui(ui);
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.add_enabled_ui(connected && w.now.is_some() && !w.input.busy, |ui| send = ui_util::primary_button(ui, "Write").clicked());
                w.input.status_ui(ui);
            });
        if send {
            let text = w.input.value();
            w.input.start();
            let _ = self.cmd.send(Cmd::Write(w.node.clone(), text));
        }
        if !open {
            self.write = None;
        }
    }

    fn add_watch(&mut self, node: NodeId, name: String) {
        if !self.watch.iter().any(|w| w.node == node) {
            self.watch.push(WatchRow { node: node.clone(), name, v: ValueText::default() });
            if self.connected.is_some() && !self.reading {
                self.reading = true;
                let _ = self.cmd.send(Cmd::Read(vec![node]));
            }
        }
    }

    fn connect(&mut self) {
        let cfg = ConnCfg {
            url: self.url.clone(),
            endpoint: self.endpoint.clone(),
            user: self.use_user.then(|| (self.user.clone(), self.password.clone())),
            timeout: Duration::from_millis(self.timeout_ms),
        };
        self.connecting = true;
        let note = if self.endpoint.mode != MessageSecurityMode::None {
            " (first secure connect creates a client certificate — this can take a while)"
        } else {
            ""
        };
        self.set_status(format!("Connecting to {}{note} ...", self.url), false);
        let _ = self.cmd.send(Cmd::Connect(cfg));
    }

    fn tree(&mut self, ui: &mut egui::Ui, parent: &NodeId) {
        match self.children.get(parent).cloned() {
            None => {
                self.request_browse(parent.clone());
                ui_util::spinner(ui, 18.0);
            }
            Some(Err(e)) => {
                ui.colored_label(ui_util::ERR, trm(&e));
            }
            Some(Ok(kids)) if kids.is_empty() => {
                ui.weak(tr("(empty)"));
            }
            Some(Ok(kids)) => {
                for c in kids.iter() {
                    self.tree_node(ui, c);
                }
            }
        }
    }

    fn tree_node(&mut self, ui: &mut egui::Ui, c: &Child) {
        let icon = match c.class {
            NodeClass::Variable => "🔹",
            NodeClass::Method => "⚙",
            NodeClass::Object => "📁",
            _ => "▫",
        };
        let is_sel = self.selected.as_ref() == Some(&c.node_id);
        let text = format!("{icon} {}", c.name);
        if matches!(c.class, NodeClass::Variable | NodeClass::Method) {
            let r = ui.selectable_label(is_sel, text).on_hover_text(c.node_id.to_string());
            if r.clicked() {
                self.select(&c.node_id);
            }
            if r.double_clicked() && c.class == NodeClass::Variable {
                self.add_watch(c.node_id.clone(), c.name.clone());
            }
            return;
        }
        let id = ui.make_persistent_id(("opc_node", c.node_id.to_string()));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
            .show_header(ui, |ui| {
                let r = ui.selectable_label(is_sel, text).on_hover_text(c.node_id.to_string());
                if r.clicked() {
                    self.select(&c.node_id);
                }
            })
            .body(|ui| self.tree(ui, &c.node_id));
    }

    fn connection_ui(&mut self, ui: &mut egui::Ui) {
        let connected = self.connected.is_some();
        let free = !connected && !self.connecting;
        let mut connect = false;
        fields(ui, |ui| {
            field(ui, free, tr("Address of the server"), 310.0, |ui| {
                let r = ui_util::text(ui, &mut self.url, 300.0);
                connect = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            if free {
                field(ui, true, "", 150.0, |ui| switch(ui, &mut self.use_user, tr("Server needs a login")));
            }
            if self.use_user {
                field(ui, free, tr("User"), 120.0, |ui| ui_util::text(ui, &mut self.user, 110.0));
                field(ui, free, tr("Password"), 120.0, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.password).password(true).desired_width(110.0).margin(egui::vec2(6.0, 4.0)));
                });
            }
            field(ui, true, "", 240.0, |ui| {
                if connected {
                    if ui.button(tr("⏹ Disconnect")).clicked() {
                        let _ = self.cmd.send(Cmd::Disconnect);
                    }
                    ui_util::status_pill(ui, ui_util::OK, "Connected", true);
                } else {
                    ui.add_enabled_ui(free, |ui| connect |= ui_util::primary_button(ui, "▶ Connect").clicked());
                    if self.connecting {
                        ui_util::status_pill(ui, ui_util::WARN, "Connecting", true);
                    }
                }
            });
        });
        if self.advanced {
            fields(ui, |ui| {
                field(ui, free, tr("Security"), 440.0, |ui| {
                    egui::ComboBox::from_id_salt("opc_ep").selected_text(self.endpoint.label()).width(230.0).show_ui(ui, |ui| {
                        for e in self.endpoints.clone() {
                            let l = e.label();
                            ui.selectable_value(&mut self.endpoint, e, l);
                        }
                    });
                    if ui.button(tr("Get Endpoints")).clicked() {
                        let _ = self.cmd.send(Cmd::Endpoints(self.url.clone()));
                        self.set_status("Requesting endpoints ...", false);
                    }
                });
                field(ui, free, tr("Wait for an answer"), 100.0, |ui| number(ui, egui::DragValue::new(&mut self.timeout_ms).range(1000..=60000).suffix(" ms")));
            });
        }
        if connect && free {
            self.connect();
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.process_events();
        let connected = self.connected.is_some();
        if connected && self.auto && !self.reading && !self.watch.is_empty() && Instant::now() >= self.next_auto {
            self.next_auto = Instant::now() + Duration::from_millis(self.auto_ms.max(100));
            self.reading = true;
            let _ = self.cmd.send(Cmd::Read(self.watch.iter().map(|w| w.node.clone()).collect()));
        }
        if connected && self.auto {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let busy = self.connecting || !self.pending.is_empty();
        ui_util::status_bar(ctx, "opc_status", &self.status, self.is_err, busy);
        ui_util::top_panel(ctx, "opc_top", |ui| {
            ui_util::page_header(ui, "🏭", "OPC UA Client", "Watch and write the values of an OPC UA server", "opcua");
            let mut more = self.advanced;
            ui_util::step(ui, 1, tr("Connect to the server"), Some(&mut more), |ui| self.connection_ui(ui));
            self.advanced = more;
        });

        let frame = egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(12.0, 4.0));
        if !connected && self.watch.is_empty() {
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                if self.connecting {
                    ui_util::loading_state(ui, &format!("Connecting to {}", self.url), None);
                } else {
                    ui_util::empty_state(ui, "🏭", "Not connected yet", "Enter the address of the server and press Connect. Its folders and values appear here.");
                }
            });
            return;
        }

        egui::SidePanel::left("opc_tree").resizable(true).default_width(300.0).show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.strong(tr("Values on the server"));
                if connected && ui.small_button("⟳").on_hover_text(tr("Reload tree")).clicked() {
                    self.children.clear();
                    self.pending.clear();
                }
            });
            ui.label(egui::RichText::new(tr("Double-click a value 🔹 to watch it")).small().weak());
            ui.separator();
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                if connected {
                    let root = Child { node_id: ObjectId::ObjectsFolder.into(), name: "Objects".into(), class: NodeClass::Object };
                    self.tree_node(ui, &root);
                } else {
                    ui.weak(tr("Not connected"));
                }
            });
        });

        let has_attrs = connected && self.selected.is_some();
        // Never more than half, so that the watch list stays in view.
        let half = ctx.available_rect().height() / 2.0;
        egui::TopBottomPanel::bottom("opc_attrs").resizable(true).default_height(170.0).max_height(half).show_animated(ctx, has_attrs, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.strong(tr("Attributes"));
                if let Some(n) = self.selected.clone() {
                    if ui.small_button(tr("➕ Add to watch")).clicked() {
                        let name = self
                            .attrs
                            .iter()
                            .find(|a| a.0 == "DisplayName")
                            .map(|a| a.1.clone())
                            .unwrap_or_else(|| n.to_string());
                        self.add_watch(n.clone(), name);
                    }
                    let get = |k: &str| self.attrs.iter().find(|a| a.0 == k).map(|a| a.1.clone());
                    let variable = self.attrs_of.as_ref() == Some(&n) && get("NodeClass").as_deref() == Some("Variable");
                    let name = get("DisplayName").unwrap_or_default();
                    if ui.add_enabled(connected && variable, egui::Button::new(tr("✏ Write...")).small()).clicked() {
                        self.open_write(n.clone(), name);
                    }
                    if ui.small_button("⟳").clicked() {
                        self.select(&n);
                    }
                }
            });
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("opc_attr_grid").striped(true).num_columns(2).show(ui, |ui| {
                    if self.attrs_of.is_some() && self.attrs_of == self.selected {
                        for (k, v) in &self.attrs {
                            ui.label(k);
                            ui.add(egui::Label::new(v).wrap());
                            ui.end_row();
                        }
                    }
                });
            });
        });

        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("Watch list"));
                let row = self.watch_sel.and_then(|i| self.watch.get(i)).map(|w| (w.node.clone(), w.name.clone()));
                let b = ui.add_enabled(connected && row.is_some(), egui::Button::new(tr("✏ Write...")));
                if b.on_hover_text(tr("Or double-click a value")).clicked() {
                    let (node, name) = row.clone().unwrap();
                    self.open_write(node, name);
                }
                if ui.add_enabled(row.is_some(), egui::Button::new(tr("Remove"))).clicked() {
                    if let Some(i) = self.watch_sel.take() {
                        if i < self.watch.len() {
                            self.watch.remove(i);
                        }
                    }
                }
                switch(ui, &mut self.auto, tr("Repeat every"));
                number(ui, egui::DragValue::new(&mut self.auto_ms).range(100..=3_600_000).suffix(" ms"));
                ui.menu_button(tr("More ⏷"), |ui| {
                    if ui.add_enabled(connected && !self.reading, egui::Button::new(tr("Read now"))).clicked() {
                        self.reading = true;
                        let _ = self.cmd.send(Cmd::Read(self.watch.iter().map(|w| w.node.clone()).collect()));
                        ui.close_menu();
                    }
                    if ui.button(tr("Copy CSV")).clicked() {
                        let mut s = ui_util::csv_row(&["Name", "NodeId", "Value", "Type", "Status", "Timestamp"]);
                        for w in &self.watch {
                            s += &ui_util::csv_row(&[
                                w.name.to_string(),
                                w.node.to_string(),
                                w.v.value.to_string(),
                                w.v.vtype.to_string(),
                                w.v.status.to_string(),
                                w.v.time.to_string(),
                            ]);
                        }
                        ui.ctx().copy_text(s);
                        ui.close_menu();
                    }
                    if ui.button(tr("Clear")).clicked() {
                        self.watch.clear();
                        self.watch_sel = None;
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.label(tr("Add by NodeId"));
                    ui.horizontal(|ui| {
                        let r = ui_util::text(ui, &mut self.add_node, 200.0).on_hover_text(tr("e.g. ns=2;s=Channel1.Device1.Tag1 or ns=3;i=1001"));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button(tr("Add")).clicked() || enter {
                            match NodeId::from_str(self.add_node.trim()) {
                                Ok(n) => {
                                    let name = n.to_string();
                                    self.add_watch(n, name);
                                    ui.close_menu();
                                }
                                Err(_) => self.set_status(format!("Invalid NodeId '{}'", self.add_node), true),
                            }
                        }
                    });
                });
            });
            if self.connecting {
                ui_util::loading_state(ui, &format!("Connecting to {}", self.url), None);
                return;
            }
            if self.watch.is_empty() {
                ui_util::empty_state(ui, "👈", "Choose the values to watch", "Open a folder on the left and double-click a value");
                return;
            }
            let rows = &self.watch;
            let dbl = ui_util::table(
                ui,
                "opc_watch",
                &[("Name", 150.0), ("NodeId", 160.0), ("Value", 130.0), ("Type", 95.0), ("Status", 75.0), ("Source time", 150.0)],
                rows.len(),
                &mut self.watch_sel,
                |r, c| {
                    let w = &rows[r];
                    match c {
                        0 => w.name.clone(),
                        1 => w.node.to_string(),
                        2 => w.v.value.clone(),
                        3 => w.v.vtype.clone(),
                        4 => w.v.status.clone(),
                        _ => w.v.time.clone(),
                    }
                },
            );
            if let Some(r) = dbl {
                let (n, name) = (self.watch[r].node.clone(), self.watch[r].name.clone());
                self.select(&n);
                if connected {
                    self.open_write(n, name);
                }
            }
        });
        self.write_window(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua::server::node_manager::memory::{simple_node_manager, SimpleNodeManager};
    use opcua::server::address_space::VariableBuilder;
    use opcua::server::diagnostics::NamespaceMetadata;
    use opcua::server::{ServerBuilder, ServerEndpoint, ServerUserToken, ANONYMOUS_USER_TOKEN_ID};

    /// Starts a real OPC UA server on a free local port, with some variables in namespace urn:points.
    fn start_server() -> u16 {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let tokens = [ANONYMOUS_USER_TOKEN_ID.to_string(), "user1".to_string()];
                let (server, handle) = ServerBuilder::new()
                    .application_name("test-server")
                    .application_uri("urn:test-server")
                    .host("127.0.0.1")
                    .port(port)
                    .pki_dir(std::env::temp_dir().join(format!("anysupply-opcua-test-{port}")))
                    .add_user_token("user1", ServerUserToken::user_pass("user1", "secret"))
                    .add_endpoint("none", ServerEndpoint::new_none("/", &tokens))
                    .discovery_urls(vec!["/".to_owned()])
                    .with_node_manager(simple_node_manager(NamespaceMetadata { namespace_uri: "urn:points".into(), ..Default::default() }, "points"))
                    .build()
                    .unwrap();
                let points = handle.node_managers().get_of_type::<SimpleNodeManager>().unwrap();
                let ns = handle.get_namespace_index("urn:points").unwrap();
                {
                    let mut space = points.address_space().write();
                    let folder: NodeId = ObjectId::ObjectsFolder.into();
                    let mut add = |name: &str, value: Variant, writable: bool| {
                        let dtype = value.scalar_type_id().unwrap();
                        let b = VariableBuilder::new(&NodeId::new(ns, name), name, name).data_type(NodeId::new(0, dtype as u32)).value(value);
                        let b = if writable { b.writable() } else { b };
                        b.organized_by(folder.clone()).insert(&mut *space);
                    };
                    add("Setpoint", 20.5f32.into(), true);
                    add("Run", false.into(), true);
                    add("Mode", 1u16.into(), true);
                    add("Label", Variant::from("a"), true);
                    add("Fixed", 1i32.into(), false);
                }
                let _keep = handle;
                server.run().await.unwrap();
            });
        });
        port
    }

    fn next(rx: &Receiver<Evt>) -> Evt {
        rx.recv_timeout(Duration::from_secs(30)).expect("no event from OPC UA worker")
    }

    fn cfg(port: u16, user: Option<(&str, &str)>) -> ConnCfg {
        ConnCfg {
            url: format!("opc.tcp://127.0.0.1:{port}/"),
            endpoint: EndpointChoice::none(),
            user: user.map(|(u, p)| (u.to_string(), p.to_string())),
            timeout: Duration::from_secs(3),
        }
    }

    fn connect(tx: &UnboundedSender<Cmd>, rx: &Receiver<Evt>, c: ConnCfg) -> Result<String, String> {
        tx.send(Cmd::Connect(c)).unwrap();
        match next(rx) {
            Evt::Connected(i) => Ok(i),
            Evt::Disconnected(r) => Err(r.unwrap_or_default()),
            _ => panic!("unexpected event"),
        }
    }

    #[test]
    fn browse_and_read_against_local_server() {
        let port = start_server();
        let (tx, rx) = spawn(egui::Context::default());

        // The server needs a moment to start listening.
        let mut endpoints = Err(String::new());
        for _ in 0..50 {
            tx.send(Cmd::Endpoints(format!("opc.tcp://127.0.0.1:{port}/"))).unwrap();
            if let Evt::Endpoints(r) = next(&rx) {
                endpoints = r;
                if endpoints.is_ok() {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(endpoints.unwrap(), vec![EndpointChoice::none()]);

        connect(&tx, &rx, cfg(port, None)).expect("anonymous connect");

        tx.send(Cmd::Browse(ObjectId::ObjectsFolder.into())).unwrap();
        let Evt::Browsed(_, Ok(kids)) = next(&rx) else { panic!("browse failed") };
        let server = kids.iter().find(|c| c.name == "Server").expect("Server object in Objects folder");
        assert_eq!(server.class, NodeClass::Object);
        assert_eq!(server.node_id, NodeId::new(0, 2253));

        let state = NodeId::from_str("i=2259").unwrap(); // Server_ServerStatus_State
        let time = NodeId::from_str("i=2258").unwrap(); // Server_ServerStatus_CurrentTime
        let bogus = NodeId::from_str("ns=0;i=999999").unwrap();
        tx.send(Cmd::Read(vec![state.clone(), time.clone(), bogus])).unwrap();
        let Evt::Values(Ok(vals)) = next(&rx) else { panic!("read failed") };
        assert_eq!(vals[0].1.value, "0", "ServerState Running = 0");
        assert_eq!(vals[0].1.vtype, "Int32");
        assert_eq!(vals[1].1.vtype, "DateTime");
        assert!(!vals[1].1.time.is_empty() || !vals[1].1.value.is_empty());
        assert!(vals[2].1.status.contains("BadNodeIdUnknown"), "{:?}", vals[2].1);

        tx.send(Cmd::Attributes(time.clone())).unwrap();
        let Evt::Attributes(_, Ok(attrs)) = next(&rx) else { panic!("attributes failed") };
        let get = |k: &str| attrs.iter().find(|a| a.0 == k).map(|a| a.1.clone()).unwrap_or_default();
        assert_eq!(get("NodeClass"), "Variable");
        assert_eq!(get("DisplayName"), "CurrentTime");
        assert!(get("AccessLevel").starts_with("Read"));

        // User / password login.
        assert!(connect(&tx, &rx, cfg(port, Some(("user1", "wrong")))).is_err());
        connect(&tx, &rx, cfg(port, Some(("user1", "secret")))).expect("user/password connect");
        tx.send(Cmd::Disconnect).unwrap();
        assert!(matches!(next(&rx), Evt::Disconnected(None)));
    }

    #[test]
    fn write_values_to_local_server() {
        let port = start_server();
        let (tx, rx) = spawn(egui::Context::default());
        while connect(&tx, &rx, cfg(port, None)).is_err() {
            std::thread::sleep(Duration::from_millis(100));
        }
        // The namespace index is the last entry of NamespaceArray.
        tx.send(Cmd::Point(NodeId::new(0, 2255))).unwrap();
        let Evt::Point(_, Ok(v)) = next(&rx) else { panic!("read failed") };
        let ns = v.value.split(", ").position(|n| n.contains("urn:points")).unwrap() as u16;
        let write = |name: &str, text: &str| -> Result<(String, String), String> {
            tx.send(Cmd::Write(NodeId::new(ns, name), text.into())).unwrap();
            let Evt::Written(_, r) = next(&rx) else { panic!("unexpected event") };
            r?;
            let Evt::Point(_, v) = next(&rx) else { panic!("unexpected event") };
            v.map(|v| (v.value, v.vtype))
        };
        let ok = |v: &str, t: &str| Ok((v.to_string(), t.to_string()));
        assert_eq!(write("Setpoint", "22.25"), ok("22.25", "Float"));
        assert_eq!(write("Run", "true"), ok("true", "Boolean"));
        assert_eq!(write("Mode", "3"), ok("3", "UInt16"));
        assert_eq!(write("Label", "ชั้น 2"), ok("ชั้น 2", "String"));
        assert_eq!(write("Mode", "-1").unwrap_err(), "'-1' is not a valid UInt16 value");
        assert!(write("Fixed", "2").unwrap_err().contains("BadNotWritable") || write("Fixed", "2").unwrap_err().contains("BadUserAccessDenied"));
        assert!(write("Missing", "2").unwrap_err().contains("BadNodeIdUnknown"));
    }

    #[test]
    fn values_to_write() {
        for (t, text) in [("Boolean", "true"), ("SByte", "-5"), ("Int64", "-9000000000"), ("UInt64", "18446744073709551615"), ("Double", "0.1"), ("LocalizedText", "x")] {
            let v = variant_from_text(t, None, text).unwrap();
            assert_eq!((variant_text(&v), v.scalar_type_id().unwrap().to_string()), (text.to_string(), t.to_string()));
        }
        // A time can be edited in the form in which it is shown.
        let time = variant_from_text("DateTime", None, "2026-12-25T10:00:00Z").unwrap();
        assert_eq!(variant_from_text("DateTime", None, &variant_text(&time)).unwrap(), time);
        for (t, text) in [("Byte", "256"), ("Float", "1e99"), ("Boolean", "x"), ("Structure", "1"), ("Int32[]", "1")] {
            assert!(variant_from_text(t, None, text).is_err(), "{t}");
        }
    }

    #[test]
    fn connect_to_closed_port_fails() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (tx, rx) = spawn(egui::Context::default());
        let e = connect(&tx, &rx, cfg(port, None)).unwrap_err();
        assert!(e.contains("GetEndpoints failed"), "{e}");
    }

    #[test]
    fn data_type_names() {
        assert_eq!(data_type_name(&NodeId::new(0, 11u32)), "Double");
        assert_eq!(data_type_name(&NodeId::new(2, 11u32)), "ns=2;i=11");
    }
}
