// OPC UA Client: connect (None / Sign / SignAndEncrypt, anonymous or user/password),
// browse the address space, read node attributes and poll a watch list.

use crate::ui_util;
use eframe::egui;
use opcua::client::{ClientBuilder, IdentityToken, Password, Session};
use opcua::types::{
    AttributeId, BrowseDescription, BrowseDirection, BrowseResultMask, DataValue, EndpointDescription,
    MessageSecurityMode, NodeClass, NodeId, NumericRange, ObjectId, QualifiedName, ReadValueId, ReferenceTypeId,
    StatusCode, TimestampsToReturn, Variant,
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
}

pub enum Evt {
    Endpoints(Result<Vec<EndpointChoice>, String>),
    Connected(String),
    Disconnected(Option<String>),
    Browsed(NodeId, Result<Vec<Child>, String>),
    Values(Result<Vec<(NodeId, ValueText)>, String>),
    Attributes(NodeId, Result<Vec<(String, String)>, String>),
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
            auto: true,
            auto_ms: 1000,
            next_auto: Instant::now(),
            reading: false,
            status: "Enter the server endpoint URL and press Connect".into(),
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
                ui.colored_label(ui_util::ERR, e);
            }
            Some(Ok(kids)) if kids.is_empty() => {
                ui.weak("(empty)");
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
        egui::TopBottomPanel::top("opc_top").show(ctx, |ui| {
            ui.add_space(4.0);
            ui_util::page_header(ui, "🏭", "OPC UA Client", "Browse the address space, read attributes and watch values");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Endpoint URL:");
                ui_util::text(ui, &mut self.url, 260.0);
                if ui.button("Get Endpoints").clicked() {
                    let _ = self.cmd.send(Cmd::Endpoints(self.url.clone()));
                    self.set_status("Requesting endpoints ...", false);
                }
                ui.label("Security:");
                egui::ComboBox::from_id_salt("opc_ep").selected_text(self.endpoint.label()).width(230.0).show_ui(ui, |ui| {
                    for e in self.endpoints.clone() {
                        let l = e.label();
                        ui.selectable_value(&mut self.endpoint, e, l);
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.use_user, "User / password");
                ui.add_enabled_ui(self.use_user, |ui| {
                    ui_util::text(ui, &mut self.user, 110.0);
                    ui.add(egui::TextEdit::singleline(&mut self.password).password(true).desired_width(110.0));
                });
                ui.label("Timeout:");
                ui.add(egui::DragValue::new(&mut self.timeout_ms).range(1000..=60000).suffix(" ms"));
                if connected {
                    if ui.button("Disconnect").clicked() {
                        let _ = self.cmd.send(Cmd::Disconnect);
                    }
                    ui_util::status_pill(ui, ui_util::OK, "Connected", true);
                } else {
                    ui.add_enabled_ui(!self.connecting, |ui| {
                        if ui_util::primary_button(ui, "🔗 Connect").clicked() {
                            self.connect();
                        }
                    });
                    if self.connecting {
                        ui_util::spinner(ui, 20.0);
                    }
                }
            });
            ui.add_space(2.0);
        });

        egui::SidePanel::left("opc_tree").resizable(true).default_width(300.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Address space");
                if connected && ui.small_button("⟳").on_hover_text("Reload tree").clicked() {
                    self.children.clear();
                    self.pending.clear();
                }
            });
            ui.separator();
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                if connected {
                    let root = Child { node_id: ObjectId::ObjectsFolder.into(), name: "Objects".into(), class: NodeClass::Object };
                    self.tree_node(ui, &root);
                } else {
                    ui.weak("Not connected");
                }
            });
        });

        egui::TopBottomPanel::bottom("opc_attrs").resizable(true).default_height(170.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Attributes");
                if let Some(n) = self.selected.clone() {
                    if ui.small_button("➕ Add to watch").clicked() {
                        let name = self
                            .attrs
                            .iter()
                            .find(|a| a.0 == "DisplayName")
                            .map(|a| a.1.clone())
                            .unwrap_or_else(|| n.to_string());
                        self.add_watch(n.clone(), name);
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

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Watch list");
                ui.label("NodeId:");
                let r = ui_util::text(ui, &mut self.add_node, 170.0).on_hover_text("e.g. ns=2;s=Channel1.Device1.Tag1 or ns=3;i=1001");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Add").clicked() || enter {
                    match NodeId::from_str(self.add_node.trim()) {
                        Ok(n) => {
                            let name = n.to_string();
                            self.add_watch(n, name);
                        }
                        Err(_) => self.set_status(format!("Invalid NodeId '{}'", self.add_node), true),
                    }
                }
                ui.separator();
                ui.checkbox(&mut self.auto, "Read every");
                ui.add(egui::DragValue::new(&mut self.auto_ms).range(100..=3_600_000).suffix(" ms"));
                if ui.add_enabled(connected && !self.reading, egui::Button::new("Read now")).clicked() {
                    self.reading = true;
                    let _ = self.cmd.send(Cmd::Read(self.watch.iter().map(|w| w.node.clone()).collect()));
                }
                if ui.button("Remove").clicked() {
                    if let Some(i) = self.watch_sel.take() {
                        if i < self.watch.len() {
                            self.watch.remove(i);
                        }
                    }
                }
                if ui.button("Clear").clicked() {
                    self.watch.clear();
                    self.watch_sel = None;
                }
                if ui.button("Copy CSV").clicked() {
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
                }
            });
            if self.connecting {
                ui_util::loading_state(ui, &format!("Connecting to {}", self.url), None);
                return;
            }
            if self.watch.is_empty() {
                ui_util::empty_state(ui, "🏭", "Watch list is empty", "Double-click a variable in the tree, or type a NodeId and press Add");
                return;
            }
            let rows = &self.watch;
            let dbl = ui_util::table(
                ui,
                "opc_watch",
                &[("Name", 150.0), ("NodeId", 180.0), ("Value", 140.0), ("Type", 70.0), ("Status", 90.0), ("Source time", 150.0)],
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
                let n = self.watch[r].node.clone();
                self.select(&n);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua::server::{ServerBuilder, ServerEndpoint, ServerUserToken, ANONYMOUS_USER_TOKEN_ID};

    /// Starts a real OPC UA server (core namespace only) on a free local port.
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
                    .build()
                    .unwrap();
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
