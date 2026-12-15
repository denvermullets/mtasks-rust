//! JSON text-frame control protocol (ADR 0011): requests with ids, responses matched by id,
//! and pushed events. Unknown message types are ignored, never errors.
//!
//! Wire shapes (every frame has a `type` tag):
//! - request  (client -> Host): `{"type":"<call>","id":7, ...call fields}`
//! - response (Host -> client): `{"type":"response","id":7,"ok":true,"result":{..}}` or
//!   `{"type":"response","id":7,"ok":false,"error":{"code":"not_found","message":".."}}`
//! - event    (Host -> client): `{"type":"<event>", ...event fields}` (no id)
//!
//! Adding a call: add a variant to [`Call`] (snake_case name = wire `type`; fields sit beside
//! `id`), define a `Serialize + Deserialize` result struct for its reply, and have the Host
//! answer with [`Response::ok`]. Adding an event: add a variant to [`Event`]. Keep the trailing
//! `Unknown` variants last; they are what makes newer peers' messages decode to "ignore".

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Correlates a response with its request. Chosen by the client.
pub type RequestId = u64;

/// Monotonic roster version; every full / delta / notify carries one.
pub type Revision = u64;

/// Which kind of client a connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Desktop,
    Device,
}

/// Terminal state as shown in the roster. A Terminal that is not `Stopped` is Open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalState {
    Stopped,
    NeedsYou,
    Working,
    Idle,
    /// A state a newer Host sent that this client doesn't know.
    #[serde(other)]
    Unknown,
}

/// Who last typed into a Terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputHolder {
    pub kind: ClientKind,
    /// Paired device's display name; `None` for the desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

/// Why a Stopped Terminal stopped, when it did not stop by the user's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndedReason {
    /// The Host crashed while the Terminal was Open (ADR 0008). Cleared when
    /// the Terminal is started again.
    HostCrashed,
    /// The shell exited by itself (JRST-869). The Terminal stays Stopped with
    /// its last screen until `Restart` (or close); `Attach` shows the screen
    /// and starts nothing. Not kept across a Host restart.
    Exited,
    /// A reason a newer Host sent that this client doesn't know.
    #[serde(other)]
    Unknown,
}

/// What a Terminal is waiting on the person for (JRST-868). Mirrors the
/// attention kinds the Host folds from a program's signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    /// The program can't go on without the person (a permission prompt, say).
    Blocked,
    /// The program failed and stopped.
    Error,
    /// The program finished and the result is ready to read.
    Done,
    /// The program asked for a desktop notification.
    Notified,
    /// The program rang the bell (badge only; the Terminal stays Idle).
    Bell,
    /// A kind a newer Host sent that this client doesn't know.
    #[serde(other)]
    Unknown,
}

/// One Terminal in the roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub terminal_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    pub state: TerminalState,
    pub busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_holder: Option<InputHolder>,
    /// Set on a Stopped Terminal the Host's crash ended (JRST-844).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<EndedReason>,
    /// 0-based place among the Terminals of its Tab. Clients order a Tab's
    /// Terminals by this (reorder and move calls change it, so they arrive as
    /// ordinary upserts). Absent from an older Host = 0.
    #[serde(default)]
    pub position: u32,
    /// What the Terminal waits on the person for, if anything. Older Hosts
    /// never send it (= None); older clients ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<NeedKind>,
    /// Program and branch for the Terminals section row (JRST-830). Older
    /// Hosts never send it (= None); older clients ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<SidebarInfo>,
}

/// What a Terminals-section row shows besides the Terminal's name: the
/// foreground program and the git branch (JRST-830). Every part is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarInfo {
    /// The program's own status title, when it reported one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The foreground program's name (a shell at its prompt gives the shell's).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// The program is Claude Code (gets the Claude mark).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude: bool,
    /// The git branch of the shell's folder. Git is read only while a client
    /// is attached, so this is the last value read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl SidebarInfo {
    /// `None` when there is nothing to show, so an empty value is never sent.
    pub fn or_none(self) -> Option<SidebarInfo> {
        (self != SidebarInfo::default()).then_some(self)
    }
}

/// A client request body. Serialised with a `type` tag; the id lives in [`Request`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Call {
    /// Ask for the roster (the Host replies with [`RosterResult`]).
    List,
    /// Open the "Pair a phone" window: mint a one-time pairing token (local socket only).
    BeginPairing,
    /// Close the "Pair a phone" window: void the live pairing token (local
    /// socket only). Harmless when there is none.
    EndPairing,
    /// Approve the device waiting under `pairing_id` (from [`Event::Pairing`]);
    /// the Host issues it a device secret and admits it (local socket only).
    /// `NotFound` if that pairing is gone (denied, timed out, device left).
    ApprovePairing { pairing_id: String },
    /// Deny the device waiting under `pairing_id`: it is closed and its token
    /// stays spent (local socket only).
    DenyPairing { pairing_id: String },
    /// List the Paired devices (local socket only). The Host replies with [`DevicesResult`].
    ListDevices,
    /// Remove a Paired device and end its live connections at once (local
    /// socket only, JRST-857). Answers `Done {}`; unknown device is `NotFound`.
    RemoveDevice { device_id: String },
    /// A Paired device unpairs itself (JRST-858): its own row is removed and
    /// its connection closed right after the `Done {}` answer. From a client
    /// that is not a Paired device this is `Invalid`.
    Unpair {},
    /// Ask whether the Host is reachable from the tailnet (local socket only).
    /// Replies with [`TailnetResult`]; when it is unavailable this also asks
    /// the Host to try again (Tailscale may have started since).
    Tailnet,
    /// One-time import of the app's existing Terminal records (local socket
    /// only; refused once the Host holds any record).
    Import { terminals: Vec<ImportTerminal> },
    /// Create a Terminal at the end of a Tab. It starts Stopped; its shell
    /// starts on first attach. `team_id` / `project_id` become the start label.
    Create {
        tab_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<String>,
    },
    /// "I'm showing this Terminal, stream it" (ADR 0011). Starts a Stopped
    /// Terminal. The Host then sends a snapshot (binary frames, all at the
    /// returned `seq`), then Output frames from `seq + 1`.
    Attach { terminal_id: String },
    /// Start a Stopped Terminal the person chose to restart (JRST-869), even
    /// one whose shell exited by itself (which `Attach` only shows). Answered
    /// and streamed like `Attach`; clears `ended`.
    Restart { terminal_id: String },
    /// Stop streaming a Terminal to this client. The Terminal keeps running;
    /// detaching one that is not attached (or is Stopped) is fine.
    Detach { terminal_id: String },
    /// Attach an Open Terminal from the last seq this client saw (ADR 0011).
    /// If the Host's replay ring still holds every frame after `last_seq`, it
    /// sends exactly those (no snapshot); otherwise a snapshot, then the live
    /// stream. A Stopped Terminal is `NotFound` (use `Attach` to start it).
    Resume { terminal_id: String, last_seq: u64 },
    /// "I'm looking at this Terminal." At most one focused Terminal per client:
    /// a new focus replaces the old one, and disconnecting clears it. Clears the
    /// Terminal's Needs you. When nobody holds input, this client becomes the
    /// holder and the PTY takes its reported size; an attached holder is never
    /// displaced. Answers `Done {}`; unknown Terminal is `NotFound`.
    Focus { terminal_id: String },
    /// "I'm not looking at any Terminal" (app window lost focus, or no Host
    /// Terminal Pane is focused). Clears this client's focus so the Host stops
    /// treating its Terminals as watched and banners can fire. Holder and sizes
    /// are untouched. Always answers `Done {}`.
    Blur {},
    /// The desktop's terminal colours (local socket only, JRST-871). The Host
    /// answers `CSI ?996n` and tells mode-2031 subscribers from `light`, and
    /// starts new Terminals with this palette. Answers `Done {}`; a palette
    /// without 16 ANSI colours is `Invalid`. Devices are refused.
    SetTheme { theme: ThemeInfo },
    /// Store the Host's Rails registration (local socket only, ADR 0012): the
    /// Rails Host id, its `host`-scoped token and the Rails base URL. The Host
    /// starts reporting its Terminal states to Rails at once. Replaces any
    /// earlier registration. Answers `Done {}`; an empty field is `Invalid`.
    SetRails { host_id: String, token: String, base_url: String },
    /// Forget the Rails registration (local socket only): the desktop signed
    /// out. Reporting stops. Answers `Done {}` whether or not there was one.
    ClearRails {},
    /// Ask for the Rails registration (local socket only). Replies with
    /// [`RailsResult`], which never carries the token.
    Rails {},
    /// A logical key press for a Terminal. The Host encodes it with the
    /// Terminal's current emulator modes (ADR 0007) and writes it to the PTY;
    /// answers `Done {}`. Stopped Terminals answer `Refused`.
    /// (Who may type is JRST-800.)
    Key { terminal_id: String, key: KeyEvent },
    /// Pasted text. The Host wraps it in bracketed-paste markers only while
    /// the program has bracketed-paste mode on; answers `Done {}`.
    Paste { terminal_id: String, text: String },
    /// The size this client shows the Terminal at (cells + cell pixels).
    /// Always stored per client; the PTY follows it only while this client is
    /// the Input holder (a key, paste or mouse call makes it the holder,
    /// JRST-800). Answers `Done {}`; unknown Terminal is `NotFound`.
    ReportSize { terminal_id: String, cols: u16, rows: u16, cell_w: u16, cell_h: u16 },
    /// A pointer event in cells. Reported to the program only while it tracks
    /// the mouse (in the encoding it asked for); otherwise dropped. Answers
    /// `Done {}` either way.
    Mouse { terminal_id: String, mouse: MouseEvent },
    /// Wheel or trackpad movement. The Host's emulator decides what it means
    /// (mouse report, arrow keys on the alternate screen, or scrollback of
    /// the Host's own view); answers `Done {}`.
    Wheel { terminal_id: String, wheel: WheelEvent },
    /// Replace the Tab list (local socket only). The Host stores it and pushes
    /// [`Event::Tabs`] to every client.
    SetTabs { tabs: Vec<TabInfo> },
    /// Ask for the Tab list (the Host replies with [`TabsResult`]).
    ListTabs,
    /// Close a Terminal: end its shell, remove the record. A Busy Terminal
    /// needs `confirm`; without it the Host answers `NeedsConfirm` and changes
    /// nothing.
    Close {
        terminal_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    /// Stop one Terminal (local socket only, JRST-870): its shell ends and the
    /// record stays, Stopped; it starts again on its next Attach. A Busy
    /// Terminal needs `confirm`, otherwise `NeedsConfirm` and nothing changes.
    /// Stopping an already Stopped Terminal succeeds. Answers `Done {}`.
    Stop {
        terminal_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    /// Stop every Open Terminal (local socket only): each shell ends, the
    /// records stay Stopped, the Host keeps running (ADR 0008).
    StopAll,
    /// "Restart Terminals to update" (local socket only, JRST-842): stop every
    /// Open Terminal so the waiting Host upgrade can run (ADR 0008). Refused
    /// when no upgrade is waiting; a Busy Terminal needs `confirm`, otherwise
    /// `NeedsConfirm` and nothing changes. The Host may exec before the answer
    /// is sent, so the client treats a dropped connection as success.
    RestartToUpdate {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    /// The foreground process (group leader) of each listed Terminal's PTY
    /// (local socket only), for the desktop's Claude watcher. Open Terminals
    /// get their pid; Stopped or unknown ones are answered with `pid: None`.
    ForegroundPid { terminal_ids: Vec<String> },
    /// Rename a Terminal. The name is the user's, never the program's title.
    /// An empty (or blank) name is refused.
    Rename { terminal_id: String, name: String },
    /// Put a Terminal at `index` (0-based, clamped) among its Tab's Terminals
    /// (local socket only). The new order arrives as a roster delta carrying
    /// the changed `position`s.
    Reorder { terminal_id: String, index: u32 },
    /// Move a Terminal to the end of another Tab (local socket only). It keeps
    /// running and keeps its start label.
    MoveToTab { terminal_id: String, tab_id: String },
    /// Folder following (local socket only): every Terminal record whose start
    /// label is `start` and whose working directory is `old_cwd` gets
    /// `new_cwd`. The Host never interprets `start`.
    Retarget {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_cwd: Option<String>,
    },
    /// Ask the desktop app to open a new Tab on a team, on one of its
    /// projects' page when `project_remote_id` is set. Both are
    /// shared ids (the team's key, the project's server id) since local ids
    /// differ per device. The Host relays it as [`Event::OpenTab`] and answers
    /// [`OpenTabResult`] once the desktop has opened the Tab and stored the
    /// new Tab list. `Refused` when the desktop app isn't connected or didn't
    /// answer in time, or when it couldn't open the Tab (unknown team, ...).
    OpenTab {
        team_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_remote_id: Option<i64>,
    },
    /// The desktop's answer to [`Event::OpenTab`] (local socket only): the new
    /// Tab's id, or why it couldn't open one. Send it after the `set_tabs`
    /// that lists the Tab. Answers `Done {}`; an unknown or expired
    /// `request_id` is `NotFound`.
    TabOpened {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A call from a newer client. Never sent; decodes to "ignore".
    #[serde(other)]
    Unknown,
}

/// Result of [`Call::OpenTab`]: the Tab the desktop opened, already in the
/// Host's Tab list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTabResult {
    pub tab_id: String,
}

/// One Tab as the desktop describes it. `team` / `project` are the Tab's
/// start-label parts, inherited by Terminals created in it without their own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The Tab's folder. A `create` with no `cwd` starts in it. Absent from
    /// older desktops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// Result of [`Call::SetTabs`]: how many Tabs are stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetTabsResult {
    pub count: usize,
}

/// Result of [`Call::StopAll`]: how many Terminals were Open and are now Stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopAllResult {
    pub stopped: usize,
}

/// One Terminal's foreground process in [`ForegroundPidResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundEntry {
    pub terminal_id: String,
    /// The PTY's foreground process group leader: the shell's own pid while
    /// idle, the running program's while one is. None when Stopped/unknown.
    pub pid: Option<i32>,
}

/// Result of [`Call::ForegroundPid`]: one entry per requested id, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundPidResult {
    pub terminals: Vec<ForegroundEntry>,
}

/// Result of [`Call::Retarget`]: how many records changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetargetResult {
    pub updated: usize,
}

/// Result of [`Call::ListTabs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabsResult {
    pub tabs: Vec<TabInfo>,
}

/// Result of [`Call::List`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterResult {
    pub revision: Revision,
    pub terminals: Vec<RosterEntry>,
}

/// One Terminal record sent by [`Call::Import`], in the app's order.
/// `key` becomes the Host Terminal id unchanged; `team_id` / `project_id`
/// become the start label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportTerminal {
    pub key: String,
    pub name: String,
    pub tab_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

/// Result of [`Call::Import`]: how many records were stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportResult {
    pub imported: usize,
}

/// Result of [`Call::Create`]: the new Terminal's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateResult {
    pub terminal_id: String,
}

/// Result of [`Call::Attach`]. The snapshot frames and the Output frames that
/// follow are binary frames on the same socket and may arrive before this
/// response; `seq` is the seq the snapshot is current as of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachResult {
    pub seq: u64,
    /// The snapshot was sent as a VT re-emit (preceded by a `Resize` frame at the
    /// same seq) because the client reads no snapshot format the Host writes:
    /// show an "update JAIT" notice (ADR 0009).
    #[serde(default)]
    pub reemit: bool,
}
/// Result of [`Call::Resume`]. `replayed`: the frames after `last_seq` were
/// sent as-is (keep your Emulator, apply them in order). Otherwise a snapshot
/// (all parts at `seq`) was sent: rebuild the Emulator from it. Either way the
/// next live frame is `seq + 1`. Frames may arrive before this response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeResult {
    pub seq: u64,
    pub replayed: bool,
    /// As [`AttachResult::reemit`]: when a snapshot was sent (not `replayed`) it
    /// was a VT re-emit.
    #[serde(default)]
    pub reemit: bool,
}
/// A terminal palette (see [`Call::SetTheme`]). Colours are `[r, g, b]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeInfo {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub cursor: [u8; 3],
    pub selection: [u8; 3],
    /// A light theme: what `CSI ?996n` answers.
    pub light: bool,
    /// The 16 ANSI colours.
    pub ansi: Vec<[u8; 3]>,
}

/// Result of [`Call::Close`] and [`Call::Rename`]: nothing beyond success.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {}

/// Result of [`Call::BeginPairing`]: what the QR code holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeginPairingResult {
    /// The Host's tailnet address; `None` when Tailscale is not running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The Host's Rails Host id; `None` before the Host is registered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// One-time pairing token; works for one device.
    pub token: String,
    /// Unix seconds when the token dies.
    pub expires_at: u64,
    /// Seconds the token lasts from now.
    pub ttl_secs: u64,
}

/// Whether the Host's tailnet listener is up (behind `tailscale serve`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TailnetState {
    /// Still checking (just started).
    Starting,
    /// Tailscale is not running, signed out or the port is taken. The local
    /// socket works regardless.
    Unavailable { reason: String },
    /// Devices can reach the Host at `address` (tailnet DNS name) over HTTPS on `port`.
    Ready { address: String, port: u16 },
    /// A state from a newer Host.
    #[serde(other)]
    Unknown,
}

/// Result of [`Call::Tailnet`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailnetResult {
    pub state: TailnetState,
}

/// One Paired device as the desktop's Settings shows it (never the secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    /// Tailscale login the device belonged to when paired.
    pub login: String,
    /// Unix seconds.
    pub paired_at: i64,
    /// Unix seconds of the last accepted connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<i64>,
}

/// Result of [`Call::Rails`]: the Host's Rails registration, without its
/// token. Both `None` when the Host is not registered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RailsResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

/// Result of [`Call::ListDevices`], oldest pairing first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicesResult {
    pub devices: Vec<DeviceInfo>,
}

/// A request frame: an id plus the call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: RequestId,
    #[serde(flatten)]
    pub call: Call,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotFound,
    Invalid,
    /// The call exists only on the local socket.
    LocalOnly,
    /// Closing a Busy Terminal needs the confirm flag.
    NeedsConfirm,
    Refused,
    Internal,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
}

/// Success or failure of a request.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Ok(Value),
    Err(ErrorBody),
}

/// A response frame, matched to its request by `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub id: RequestId,
    pub outcome: Outcome,
}

impl Response {
    /// Success with a serialisable result (use `()` for "no result").
    pub fn ok<T: Serialize>(id: RequestId, result: &T) -> Self {
        let value = serde_json::to_value(result).unwrap_or(Value::Null);
        Self { id, outcome: Outcome::Ok(value) }
    }

    pub fn err(id: RequestId, code: ErrorCode, message: impl Into<String>) -> Self {
        Self { id, outcome: Outcome::Err(ErrorBody { code, message: message.into() }) }
    }

    /// Decode a success result into the call's result type.
    pub fn result_as<T: for<'de> Deserialize<'de>>(&self) -> Option<T> {
        match &self.outcome {
            Outcome::Ok(v) => serde_json::from_value(v.clone()).ok(),
            Outcome::Err(_) => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct ResponseWire {
    id: RequestId,
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ErrorBody>,
}

/// What the git bar shows for one work tree (JRST-807). Counts, not file lists.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitBar {
    /// The work tree's folder.
    pub root: String,
    /// Branch name; `None` when detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Short commit when detached (or `None` before the first commit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Commits ahead of / behind the upstream; `None` without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    #[serde(default)]
    pub staged: u32,
    #[serde(default)]
    pub modified: u32,
    #[serde(default)]
    pub untracked: u32,
    #[serde(default)]
    pub conflicted: u32,
    /// "Rebasing", "Merging", ... while git is mid-operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
}

/// A pushed event (no request id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The whole roster; sent on connect and on resume.
    RosterFull { revision: Revision, terminals: Vec<RosterEntry> },
    /// Changes since `revision - 1`: entries added or changed, and ids removed.
    RosterDelta {
        revision: Revision,
        #[serde(default)]
        upserted: Vec<RosterEntry>,
        #[serde(default)]
        removed: Vec<String>,
    },
    /// The Tab list changed (after `set_tabs`).
    Tabs { tabs: Vec<TabInfo> },
    /// A Terminal needs attention; each client shows its own banner.
    Notify { terminal_id: String, title: String, body: String },
    /// Git bar data for a Terminal some client is attached to, sent when it
    /// changes. `repo: None` = the Terminal is not in a git repo (not an error).
    Git {
        terminal_id: String,
        #[serde(default)]
        repo: Option<GitBar>,
    },
    /// The Paired device list changed (a device paired or was removed); ask
    /// again with [`Call::ListDevices`]. Carries no list: it goes to every
    /// client and the list is local-only.
    DevicesChanged {},
    /// The tailnet listener changed state (see [`TailnetState`]).
    Tailnet { state: TailnetState },
    /// A newer Host binary is installed (`waiting: true`) and will take over once
    /// no Terminal is Open, or no longer is. Also sent right after the roster
    /// when a client connects while one is waiting.
    UpdateWaiting { waiting: bool },
    /// A device is asking to pair (local socket only); the desktop shows Approve.
    Pairing { pairing_id: String, node_name: String, login: String },
    /// A pending pairing is over (approved, denied, timed out or the device
    /// left): the desktop closes its Approve dialog for `pairing_id`.
    PairingEnded { pairing_id: String },
    /// A client asked for a new Tab ([`Call::OpenTab`]); desktop only. The
    /// desktop opens it, sends `set_tabs`, then answers with
    /// [`Call::TabOpened`] carrying `request_id`.
    OpenTab {
        request_id: String,
        team_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_remote_id: Option<i64>,
    },
    /// An event from a newer Host. Never sent; decodes to "ignore".
    #[serde(other)]
    Unknown,
}

/// A frame the Host sends: a response or an event.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    Response(Response),
    Event(Event),
}

/// Result of decoding a text frame: a known message, or one to ignore (unknown `type`).
#[derive(Debug, Clone, PartialEq)]
pub enum Decoded<T> {
    Message(T),
    Ignore,
}

#[derive(Debug)]
pub enum DecodeError {
    /// Not JSON, or a known `type` with a malformed body.
    Malformed(serde_json::Error),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::Malformed(e) = self;
        write!(f, "malformed frame: {e}")
    }
}

impl std::error::Error for DecodeError {}

impl From<serde_json::Error> for DecodeError {
    fn from(e: serde_json::Error) -> Self {
        Self::Malformed(e)
    }
}

impl Request {
    pub fn new(id: RequestId, call: Call) -> Self {
        Self { id, call }
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("request serialises")
    }

    /// Decode a client text frame. Unknown call types give `Ignore`.
    pub fn decode(text: &str) -> Result<Decoded<Request>, DecodeError> {
        let req: Request = serde_json::from_str(text)?;
        Ok(match req.call {
            Call::Unknown => Decoded::Ignore,
            _ => Decoded::Message(req),
        })
    }
}

impl ServerMessage {
    pub fn encode(&self) -> String {
        match self {
            Self::Event(e) => serde_json::to_string(e).expect("event serialises"),
            Self::Response(r) => {
                let (ok, result, error) = match &r.outcome {
                    Outcome::Ok(v) => (true, Some(v.clone()), None),
                    Outcome::Err(e) => (false, None, Some(e.clone())),
                };
                let wire = ResponseWire { id: r.id, ok, result, error };
                let mut v = serde_json::to_value(wire).expect("response serialises");
                v["type"] = Value::from("response");
                v.to_string()
            }
        }
    }

    /// Decode a Host text frame. Unknown event types give `Ignore`.
    pub fn decode(text: &str) -> Result<Decoded<ServerMessage>, DecodeError> {
        let v: Value = serde_json::from_str(text)?;
        if v.get("type").and_then(Value::as_str) == Some("response") {
            let w: ResponseWire = serde_json::from_value(v)?;
            let outcome = match (w.ok, w.result, w.error) {
                (true, result, _) => Outcome::Ok(result.unwrap_or(Value::Null)),
                (false, _, Some(e)) => Outcome::Err(e),
                (false, _, None) => {
                    Outcome::Err(ErrorBody { code: ErrorCode::Unknown, message: String::new() })
                }
            };
            return Ok(Decoded::Message(ServerMessage::Response(Response { id: w.id, outcome })));
        }
        Ok(match serde_json::from_value::<Event>(v)? {
            Event::Unknown => Decoded::Ignore,
            e => Decoded::Message(ServerMessage::Event(e)),
        })
    }
}

/// A physical key (mirrors `jait_term::TermKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    /// A letter, digit or punctuation key, named by the character it types unshifted.
    Char(char),
    Space,
    Enter,
    Escape,
    Backspace,
    Tab,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    /// F1 to F12.
    F(u8),
    /// A key a newer client sent that this Host doesn't know.
    #[serde(other)]
    Unknown,
}

/// Modifier keys held (mirrors `jait_term::KeyMods`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mods {
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub logo: bool,
}

/// One key press (mirrors `jait_term::KeyInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyEvent {
    pub key: Key,
    #[serde(default)]
    pub mods: Mods,
    /// The text the key produced, if any (already shifted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Treat Option as Alt.
    #[serde(default)]
    pub option_as_alt: bool,
}

/// A mouse button (mirrors `jait_term::MouseButton`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// A button a newer client sent that this Host doesn't know.
    #[serde(other)]
    Unknown,
}

/// What the pointer did (mirrors `jait_term::MouseAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    Press(MouseButton),
    Release(MouseButton),
    Move,
    /// An action a newer client sent that this Host doesn't know.
    #[serde(other)]
    Unknown,
}

/// One pointer event (mirrors `jait_term::MouseInput`). `col`/`row` are cells
/// and may fall outside the grid during a drag; the Host clamps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub col: i32,
    pub row: i32,
    #[serde(default)]
    pub mods: Mods,
}

/// Wheel or trackpad movement (mirrors `jait_term::WheelInput`). `rows` is
/// positive toward older output and may be fractional; the Host adds up
/// fractions. `col`/`row` are the cell under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WheelEvent {
    pub rows: f32,
    pub col: i32,
    pub row: i32,
    #[serde(default)]
    pub mods: Mods,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> RosterEntry {
        RosterEntry {
            terminal_id: "t-1".into(),
            name: "build".into(),
            tab_id: Some("tab-1".into()),
            state: TerminalState::NeedsYou,
            busy: true,
            input_holder: Some(InputHolder {
                kind: ClientKind::Device,
                device_name: Some("iPhone".into()),
            }),
            ended: Some(EndedReason::HostCrashed),
            position: 3,
            need: Some(NeedKind::Error),
            sidebar: Some(SidebarInfo {
                title: "Fixing the build".into(),
                program: "claude".into(),
                claude: true,
                branch: Some("feat/jrst-830-rows".into()),
            }),
        }
    }

    fn roundtrip_event(e: Event) {
        let text = ServerMessage::Event(e.clone()).encode();
        assert_eq!(
            ServerMessage::decode(&text).unwrap(),
            Decoded::Message(ServerMessage::Event(e))
        );
    }

    #[test]
    fn unpair_and_remove_device_roundtrip() {
        let text = Request::new(5, Call::Unpair {}).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "unpair");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(5, Call::Unpair {})));
        let call = Call::RemoveDevice { device_id: "d1".into() };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "remove_device");
        assert_eq!(v["device_id"], "d1");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
    }

    #[test]
    fn begin_pairing_roundtrips() {
        let text = Request::new(4, Call::EndPairing).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "end_pairing");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(4, Call::EndPairing)));
        let text = Request::new(3, Call::BeginPairing).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "begin_pairing");
        assert_eq!(
            Request::decode(&text).unwrap(),
            Decoded::Message(Request::new(3, Call::BeginPairing))
        );
        let r = BeginPairingResult {
            address: Some("mac.tail.ts.net".into()),
            host_id: None,
            token: "abc".into(),
            expires_at: 1300,
            ttl_secs: 300,
        };
        let resp = Response::ok(3, &r);
        assert_eq!(resp.result_as::<BeginPairingResult>(), Some(r));
    }

    #[test]
    fn list_devices_roundtrips() {
        let text = Request::new(4, Call::ListDevices).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "list_devices");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(4, Call::ListDevices)));
        let r = DevicesResult {
            devices: vec![DeviceInfo {
                id: "d1".into(),
                name: "phone".into(),
                login: "me@example.com".into(),
                paired_at: 100,
                last_seen: None,
            }],
        };
        assert_eq!(Response::ok(4, &r).result_as::<DevicesResult>(), Some(r));
        roundtrip_event(Event::DevicesChanged {});
    }

    #[test]
    fn import_roundtrips() {
        let call = Call::Import {
            terminals: vec![ImportTerminal {
                key: "k1".into(),
                name: "build".into(),
                tab_id: "tab-1".into(),
                cwd: Some("/tmp".into()),
                team_id: Some("team".into()),
                project_id: None,
            }],
        };
        let text = Request::new(4, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "import");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(4, call)));
        let resp = Response::ok(4, &ImportResult { imported: 1 });
        assert_eq!(resp.result_as::<ImportResult>(), Some(ImportResult { imported: 1 }));
    }

    #[test]
    fn create_roundtrips() {
        let call = Call::Create {
            tab_id: "t1".into(),
            name: "build".into(),
            cwd: None,
            team_id: None,
            project_id: Some("p".into()),
        };
        let text = Request::new(5, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "create");
        assert!(v.get("cwd").is_none());
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(5, call)));
        let r = CreateResult { terminal_id: "x".into() };
        assert_eq!(Response::ok(5, &r).result_as::<CreateResult>(), Some(r));
    }

    #[test]
    fn restart_roundtrips() {
        let call = Call::Restart { terminal_id: "x".into() };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "restart");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
        assert_eq!(serde_json::to_string(&EndedReason::Exited).unwrap(), "\"exited\"");
    }

    #[test]
    fn attach_roundtrips() {
        let call = Call::Attach { terminal_id: "x".into() };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "attach");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
        let r = AttachResult { seq: 9, reemit: true };
        assert_eq!(Response::ok(6, &r).result_as::<AttachResult>(), Some(r));
    }

    #[test]
    fn resume_roundtrips() {
        let call = Call::Resume { terminal_id: "x".into(), last_seq: 12 };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "resume");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
        let r = ResumeResult { seq: 9, replayed: true, reemit: false };
        assert_eq!(Response::ok(6, &r).result_as::<ResumeResult>(), Some(r));
    }

    #[test]
    fn key_roundtrips() {
        let key = KeyEvent {
            key: Key::F(5),
            mods: Mods { ctrl: true, ..Mods::default() },
            text: Some("a".into()),
            option_as_alt: true,
        };
        let call = Call::Key { terminal_id: "x".into(), key };
        let text = Request::new(8, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "key");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(8, call)));
        let bare: KeyEvent = serde_json::from_str(r#"{"key":{"char":"a"}}"#).unwrap();
        assert_eq!(bare.key, Key::Char('a'));
        let enter: KeyEvent = serde_json::from_str(r#"{"key":"enter","mods":{"alt":true}}"#).unwrap();
        assert!(enter.mods.alt && !enter.mods.ctrl);
        let newer: KeyEvent = serde_json::from_str(r#"{"key":"media_play"}"#).unwrap();
        assert_eq!(newer.key, Key::Unknown);
    }

    #[test]
    fn paste_and_mouse_roundtrip() {
        let call = Call::Paste { terminal_id: "x".into(), text: "a\nb".into() };
        let text = Request::new(9, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "paste");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(9, call)));
        let mouse = MouseEvent { action: MouseAction::Press(MouseButton::Left), col: 3, row: -1, mods: Mods::default() };
        let call = Call::Mouse { terminal_id: "x".into(), mouse };
        let text = Request::new(10, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "mouse");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(10, call)));
        let mv: MouseEvent = serde_json::from_str(r#"{"action":"move","col":1,"row":2}"#).unwrap();
        assert_eq!(mv.action, MouseAction::Move);
        let newer: MouseEvent = serde_json::from_str(r#"{"action":"tilt","col":1,"row":2}"#).unwrap();
        assert_eq!(newer.action, MouseAction::Unknown);
    }

    #[test]
    fn wheel_roundtrips() {
        let wheel = WheelEvent { rows: -1.5, col: 3, row: 4, mods: Mods::default() };
        let call = Call::Wheel { terminal_id: "x".into(), wheel };
        let text = Request::new(11, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "wheel");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(11, call)));
    }

    #[test]
    fn report_size_roundtrips() {
        let call = Call::ReportSize { terminal_id: "x".into(), cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        let text = Request::new(5, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "report_size");
        assert_eq!(v["cols"], 80);
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(5, call)));
    }

    #[test]
    fn focus_roundtrips() {
        let call = Call::Focus { terminal_id: "x".into() };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "focus");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
    }

    #[test]
    fn set_theme_roundtrips() {
        let theme = ThemeInfo {
            fg: [1, 2, 3],
            bg: [4, 5, 6],
            cursor: [7, 8, 9],
            selection: [10, 11, 12],
            light: true,
            ansi: vec![[0, 0, 0]; 16],
        };
        let call = Call::SetTheme { theme };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "set_theme");
        assert_eq!(v["theme"]["light"], true);
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
    }

    #[test]
    fn blur_roundtrips() {
        let call = Call::Blur {};
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "blur");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
    }

    #[test]
    fn detach_roundtrips() {
        let call = Call::Detach { terminal_id: "x".into() };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "detach");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
        assert_eq!(Response::ok(6, &Done {}).result_as::<Done>(), Some(Done {}));
    }

    #[test]
    fn restart_to_update_roundtrips() {
        let text = Request::new(4, Call::RestartToUpdate { confirm: true }).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "restart_to_update");
        assert_eq!(v["confirm"], true);
        let call = Call::RestartToUpdate { confirm: false };
        let text = Request::new(5, call.clone()).encode();
        assert!(!text.contains("confirm"));
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(5, call)));
        let ev = Event::UpdateWaiting { waiting: true };
        let text = ServerMessage::Event(ev.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "update_waiting");
        assert_eq!(ServerMessage::decode(&text).unwrap(), Decoded::Message(ServerMessage::Event(ev)));
    }

    #[test]
    fn stop_all_roundtrips() {
        let text = Request::new(3, Call::StopAll).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "stop_all");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(3, Call::StopAll)));
        let r = StopAllResult { stopped: 2 };
        assert_eq!(Response::ok(3, &r).result_as::<StopAllResult>(), Some(r));
    }

    #[test]
    fn foreground_pid_roundtrips() {
        let call = Call::ForegroundPid { terminal_ids: vec!["a".into(), "b".into()] };
        let text = Request::new(4, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "foreground_pid");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(4, call)));
        let r = ForegroundPidResult {
            terminals: vec![
                ForegroundEntry { terminal_id: "a".into(), pid: Some(42) },
                ForegroundEntry { terminal_id: "b".into(), pid: None },
            ],
        };
        assert_eq!(Response::ok(4, &r).result_as::<ForegroundPidResult>(), Some(r));
    }

    #[test]
    fn open_tab_roundtrips() {
        let call = Call::OpenTab { team_key: "JRAN".into(), project_remote_id: Some(42) };
        let req = Request::new(9, call.clone());
        let v: Value = serde_json::from_str(&req.encode()).unwrap();
        assert_eq!(v["type"], "open_tab");
        assert_eq!(v["team_key"], "JRAN");
        assert_eq!(v["project_remote_id"], 42);
        assert_eq!(Request::decode(&req.encode()).unwrap(), Decoded::Message(req));

        let answer = Call::TabOpened { request_id: "r".into(), tab_id: Some("t".into()), error: None };
        let req = Request::new(10, answer);
        assert_eq!(Request::decode(&req.encode()).unwrap(), Decoded::Message(req));

        let ev = Event::OpenTab { request_id: "r".into(), team_key: "JRAN".into(), project_remote_id: None };
        let text = ServerMessage::Event(ev.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "open_tab");
        assert!(v.get("project_remote_id").is_none());
        assert_eq!(ServerMessage::decode(&text).unwrap(), Decoded::Message(ServerMessage::Event(ev)));

        let r = OpenTabResult { tab_id: "t".into() };
        assert_eq!(Response::ok(11, &r).result_as::<OpenTabResult>(), Some(r));
    }

    #[test]
    fn set_tabs_roundtrips() {
        let tabs =
            vec![TabInfo { id: "t".into(), name: "T".into(), team: Some("a".into()), project: None, cwd: None }];
        let call = Call::SetTabs { tabs: tabs.clone() };
        let text = Request::new(6, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "set_tabs");
        assert!(v["tabs"][0].get("project").is_none());
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, call)));
        let r = SetTabsResult { count: 1 };
        assert_eq!(Response::ok(6, &r).result_as::<SetTabsResult>(), Some(r));
        let r = TabsResult { tabs: tabs.clone() };
        assert_eq!(Response::ok(6, &r).result_as::<TabsResult>(), Some(r));
        let ev = serde_json::to_string(&Event::Tabs { tabs: tabs.clone() }).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&ev).unwrap(), Event::Tabs { tabs });
    }

    #[test]
    fn stop_roundtrip() {
        let stop = Call::Stop { terminal_id: "x".into(), confirm: true };
        let text = Request::new(6, stop.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "stop");
        assert_eq!(v["confirm"], true);
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, stop)));
        let plain = Call::Stop { terminal_id: "x".into(), confirm: false };
        let text = Request::new(7, plain.clone()).encode();
        assert!(!text.contains("confirm"));
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(7, plain)));
    }

    #[test]
    fn close_and_rename_roundtrip() {
        let close = Call::Close { terminal_id: "x".into(), confirm: true };
        let text = Request::new(6, close.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "close");
        assert_eq!(v["confirm"], true);
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(6, close)));
        // confirm defaults to false and is omitted when false.
        let plain = Call::Close { terminal_id: "x".into(), confirm: false };
        let text = Request::new(7, plain.clone()).encode();
        assert!(!text.contains("confirm"));
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(7, plain)));
        let rename = Call::Rename { terminal_id: "x".into(), name: "n".into() };
        let text = Request::new(8, rename.clone()).encode();
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(8, rename)));
        assert_eq!(Response::ok(8, &Done {}).result_as::<Done>(), Some(Done {}));
    }

    #[test]
    fn retarget_roundtrips() {
        let call = Call::Retarget { start: Some("a/p".into()), old_cwd: None, new_cwd: Some("/w".into()) };
        let text = Request::new(8, call.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "retarget");
        assert!(v.get("old_cwd").is_none());
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(8, call)));
        let r = RetargetResult { updated: 2 };
        assert_eq!(Response::ok(8, &r).result_as::<RetargetResult>(), Some(r));
    }

    #[test]
    fn request_has_type_and_id() {
        let text = Request::new(7, Call::List).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "list");
        assert_eq!(v["id"], 7);
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(7, Call::List)));
    }

    #[test]
    fn ok_response_roundtrips_and_matches_id() {
        let result = RosterResult { revision: 3, terminals: vec![entry()] };
        let msg = ServerMessage::Response(Response::ok(7, &result));
        let text = msg.encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "response");
        assert_eq!(v["id"], 7);
        assert_eq!(v["ok"], true);
        let Decoded::Message(ServerMessage::Response(r)) = ServerMessage::decode(&text).unwrap()
        else {
            panic!("expected response")
        };
        assert_eq!(r.id, 7);
        assert_eq!(r.result_as::<RosterResult>(), Some(result));
    }

    #[test]
    fn error_response_roundtrips() {
        let msg = ServerMessage::Response(Response::err(9, ErrorCode::NeedsConfirm, "busy"));
        let v: Value = serde_json::from_str(&msg.encode()).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "needs_confirm");
        assert_eq!(ServerMessage::decode(&msg.encode()).unwrap(), Decoded::Message(msg));
    }

    #[test]
    fn events_roundtrip_with_type_tag() {
        let full = Event::RosterFull { revision: 1, terminals: vec![entry()] };
        let v: Value = serde_json::from_str(&ServerMessage::Event(full.clone()).encode()).unwrap();
        assert_eq!(v["type"], "roster_full");
        assert_eq!(v["revision"], 1);
        roundtrip_event(full);
        roundtrip_event(Event::RosterDelta {
            revision: 2,
            upserted: vec![entry()],
            removed: vec!["t-2".into()],
        });
        roundtrip_event(Event::Notify {
            terminal_id: "t-1".into(),
            title: "build".into(),
            body: "needs you".into(),
        });
        roundtrip_event(Event::Git {
            terminal_id: "t-1".into(),
            repo: Some(GitBar { root: "/r".into(), branch: Some("main".into()), ahead: Some(1), staged: 2, ..GitBar::default() }),
        });
        roundtrip_event(Event::Git { terminal_id: "t-2".into(), repo: None });
        roundtrip_event(Event::Tailnet {
            state: TailnetState::Unavailable { reason: "Tailscale is not running".into() },
        });
        roundtrip_event(Event::Tailnet {
            state: TailnetState::Ready { address: "mac.tail1.ts.net".into(), port: 47821 },
        });
        roundtrip_event(Event::PairingEnded { pairing_id: "p".into() });
        for call in [
            Call::ApprovePairing { pairing_id: "p".into() },
            Call::DenyPairing { pairing_id: "p".into() },
        ] {
            let text = Request::new(5, call.clone()).encode();
            assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(5, call)));
        }
        roundtrip_event(Event::Pairing {
            pairing_id: "p".into(),
            node_name: "phone".into(),
            login: "me@example.com".into(),
        });
    }

    #[test]
    fn tailnet_call_roundtrips() {
        let text = Request::new(9, Call::Tailnet).encode();
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(9, Call::Tailnet)));
        let r = TailnetResult { state: TailnetState::Starting };
        let resp = Response::ok(9, &r);
        assert_eq!(resp.result_as::<TailnetResult>(), Some(r));
        let v: serde_json::Value = serde_json::from_str(r#"{"state":"from_the_future"}"#).unwrap();
        assert_eq!(serde_json::from_value::<TailnetState>(v).unwrap(), TailnetState::Unknown);
    }

    #[test]
    fn rails_calls_roundtrip_and_the_result_never_needs_a_token() {
        for call in [
            Call::SetRails { host_id: "7".into(), token: "t".into(), base_url: "https://j.example".into() },
            Call::ClearRails {},
            Call::Rails {},
        ] {
            let text = Request::new(3, call.clone()).encode();
            assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(3, call)));
        }
        let r = RailsResult { host_id: Some("7".into()), base_url: Some("https://j.example".into()) };
        assert_eq!(Response::ok(3, &r).result_as::<RailsResult>(), Some(r));
        let none = Response::ok(3, &RailsResult::default());
        assert_eq!(none.result_as::<RailsResult>(), Some(RailsResult::default()));
    }

    #[test]
    fn roster_entry_shape_roundtrips() {
        let e = entry();
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["state"], "needs_you");
        assert_eq!(v["input_holder"]["kind"], "device");
        assert_eq!(v["need"], "error");
        assert_eq!(v["sidebar"]["claude"], true);
        assert_eq!(serde_json::from_value::<RosterEntry>(v).unwrap(), e);
        let bare = RosterEntry { tab_id: None, input_holder: None, ended: None, need: None, sidebar: None, ..e };
        let text = serde_json::to_string(&bare).unwrap();
        assert!(!text.contains("\"need\""), "no need = no field");
        assert!(!text.contains("sidebar"), "no sidebar = no field");
        assert_eq!(serde_json::from_str::<RosterEntry>(&text).unwrap(), bare);
        // A Host that predates the field, and one that sends a kind we don't know.
        let old = r#"{"terminal_id":"t","name":"n","state":"idle","busy":false}"#;
        assert_eq!(serde_json::from_str::<RosterEntry>(old).unwrap().need, None);
        assert_eq!(serde_json::from_str::<RosterEntry>(old).unwrap().sidebar, None);
        assert_eq!(SidebarInfo::default().or_none(), None);
        let newer = r#"{"terminal_id":"t","name":"n","state":"idle","busy":false,"need":"lava"}"#;
        assert_eq!(serde_json::from_str::<RosterEntry>(newer).unwrap().need, Some(NeedKind::Unknown));
    }

    #[test]
    fn reorder_and_move_roundtrip() {
        let reorder = Call::Reorder { terminal_id: "x".into(), index: 2 };
        let text = Request::new(9, reorder.clone()).encode();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "reorder");
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(9, reorder)));
        let mv = Call::MoveToTab { terminal_id: "x".into(), tab_id: "t".into() };
        let text = Request::new(10, mv.clone()).encode();
        assert!(text.contains("\"move_to_tab\""));
        assert_eq!(Request::decode(&text).unwrap(), Decoded::Message(Request::new(10, mv)));
    }

    #[test]
    fn unknown_types_are_ignored() {
        assert_eq!(
            Request::decode(r#"{"type":"from_the_future","id":1,"x":2}"#).unwrap(),
            Decoded::Ignore
        );
        assert_eq!(
            ServerMessage::decode(r#"{"type":"from_the_future","x":2}"#).unwrap(),
            Decoded::Ignore
        );
    }

    #[test]
    fn unknown_state_does_not_fail_decoding() {
        let v = serde_json::json!({"terminal_id":"t","name":"n","state":"hovering","busy":false});
        assert_eq!(serde_json::from_value::<RosterEntry>(v).unwrap().state, TerminalState::Unknown);
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(Request::decode("not json").is_err());
        assert!(ServerMessage::decode(r#"{"type":"roster_full"}"#).is_err());
    }
}
