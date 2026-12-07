//! The Host's local listener: an owner-only Unix socket carrying one WebSocket
//! per client (ADR 0010, ADR 0011).
//!
//! `Listener::bind(data_dir)` takes an exclusive lock on `host.lock`, replaces a
//! stale `host.sock` and creates the new one with mode 0600. `accept` yields
//! only peers with the Host's own uid; everything else is closed on the spot.
//! The caller upgrades each peer with `Peer::handshake` (in its own task, so a
//! slow client cannot stall the accept loop) and gets a `Connection`, a
//! `WebSocketStream` that reads and writes whole text/binary messages of at
//! most `MAX_FRAME` bytes per frame.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::WebSocketStream;

/// Socket file name inside the data directory.
pub const SOCKET_NAME: &str = "host.sock";
/// Lock file name; held for as long as a Listener lives.
pub const LOCK_NAME: &str = "host.lock";
/// Largest WebSocket frame the Host accepts (ADR 0011).
pub const MAX_FRAME: usize = 64 * 1024;
/// Largest reassembled message (a control call may span frames).
pub const MAX_MESSAGE: usize = 1024 * 1024;

/// An upgraded client connection: one WebSocket over the Unix socket.
pub type Connection = WebSocketStream<UnixStream>;

#[derive(Debug)]
pub enum BindError {
    /// Another Host holds the lock on this data directory.
    AlreadyRunning(PathBuf),
    /// The socket path does not fit in `sockaddr_un` (about 104 bytes).
    PathTooLong(PathBuf),
    Io(io::Error),
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BindError::AlreadyRunning(p) => {
                write!(f, "another Host is already running ({})", p.display())
            }
            BindError::PathTooLong(p) => write!(f, "socket path too long: {}", p.display()),
            BindError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BindError {}

impl From<io::Error> for BindError {
    fn from(e: io::Error) -> Self {
        BindError::Io(e)
    }
}

/// The bound, locked listener. Dropping it removes the socket file.
pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
    allowed_uid: u32,
    _lock: File,
}

/// A uid-checked connection that has not yet done the WebSocket handshake.
pub struct Peer {
    stream: UnixStream,
}

impl Listener {
    /// Listen in `data_dir`, admitting only the current user. Must be called
    /// inside a tokio runtime.
    pub fn bind(data_dir: &Path) -> Result<Self, BindError> {
        // SAFETY: getuid has no preconditions and cannot fail.
        Self::bind_for_uid(data_dir, unsafe { libc::getuid() })
    }

    /// Like `bind`, admitting `allowed_uid` instead (lets tests exercise refusal).
    pub fn bind_for_uid(data_dir: &Path, allowed_uid: u32) -> Result<Self, BindError> {
        let path = data_dir.join(SOCKET_NAME);
        if path.as_os_str().len() >= 100 {
            return Err(BindError::PathTooLong(path));
        }
        fs::create_dir_all(data_dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(data_dir.join(LOCK_NAME))?;
        // SAFETY: the fd is valid for the lifetime of `lock`.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let err = io::Error::last_os_error();
            return Err(if err.kind() == io::ErrorKind::WouldBlock {
                BindError::AlreadyRunning(data_dir.to_path_buf())
            } else {
                err.into()
            });
        }
        // We hold the lock, so any existing socket file belongs to a dead Host.
        // Bind under a temp name, set 0600, then rename into place so the
        // socket is never visible with looser permissions.
        let tmp = data_dir.join(format!("{SOCKET_NAME}.{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let listener = UnixListener::bind(&tmp)?;
        let finish = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .and_then(|_| fs::rename(&tmp, &path));
        if let Err(e) = finish {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(Listener { listener, path, allowed_uid, _lock: lock })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Wait for the next peer with the allowed uid. Peers with another uid (or
    /// whose credentials cannot be read) are closed and skipped.
    pub async fn accept(&self) -> io::Result<Peer> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            match stream.peer_cred() {
                Ok(cred) if cred.uid() == self.allowed_uid => return Ok(Peer { stream }),
                _ => drop(stream),
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Peer {
    /// Run the server side of the WebSocket handshake.
    pub async fn handshake(self) -> Result<Connection, WsError> {
        let config = WebSocketConfig::default()
            .max_frame_size(Some(MAX_FRAME))
            .max_message_size(Some(MAX_MESSAGE));
        tokio_tungstenite::accept_async_with_config(self.stream, Some(config)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::AsyncReadExt;
    use tokio_tungstenite::tungstenite::Message;

    fn temp_dir() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "jh{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn me() -> u32 {
        unsafe { libc::getuid() }
    }

    async fn connect(path: &Path) -> tokio_tungstenite::WebSocketStream<UnixStream> {
        let s = UnixStream::connect(path).await.unwrap();
        tokio_tungstenite::client_async("ws://host/", s).await.unwrap().0
    }

    #[tokio::test]
    async fn socket_is_0600_and_removed_on_drop() {
        let dir = temp_dir();
        let l = Listener::bind(&dir).unwrap();
        let mode = fs::metadata(l.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(l);
        assert!(!dir.join(SOCKET_NAME).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn replaces_stale_socket() {
        let dir = temp_dir();
        fs::create_dir_all(&dir).unwrap();
        // A dead Host's leftover: a bound socket file with nobody listening.
        drop(std::os::unix::net::UnixListener::bind(dir.join(SOCKET_NAME)).unwrap());
        assert!(dir.join(SOCKET_NAME).exists());
        let l = Listener::bind(&dir).unwrap();
        let path = l.path().to_path_buf();
        let server = tokio::spawn(async move { l.accept().await.unwrap().handshake().await.map(|_| ()) });
        connect(&path).await;
        server.await.unwrap().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn same_uid_gets_a_websocket() {
        let dir = temp_dir();
        let l = Listener::bind(&dir).unwrap();
        let path = l.path().to_path_buf();
        let server = tokio::spawn(async move {
            let mut ws = l.accept().await.unwrap().handshake().await.unwrap();
            let m = ws.next().await.unwrap().unwrap();
            ws.send(m).await.unwrap();
        });
        let mut ws = connect(&path).await;
        ws.send(Message::text("ping")).await.unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("ping"));
        server.await.unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn other_uid_is_closed() {
        let dir = temp_dir();
        let l = Listener::bind_for_uid(&dir, me().wrapping_add(1)).unwrap();
        let path = l.path().to_path_buf();
        let server = tokio::spawn(async move { l.accept().await.map(|_| ()) });
        let mut s = UnixStream::connect(&path).await.unwrap();
        let mut buf = [0u8; 1];
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), s.read(&mut buf))
            .await
            .expect("peer was not closed")
            .unwrap_or(0);
        assert_eq!(n, 0);
        assert!(!server.is_finished(), "accept must keep waiting, not return the peer");
        server.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn second_host_fails_without_taking_over() {
        let dir = temp_dir();
        let first = Listener::bind(&dir).unwrap();
        match Listener::bind(&dir) {
            Err(BindError::AlreadyRunning(_)) => {}
            other => panic!("expected AlreadyRunning, got {:?}", other.err()),
        }
        // The first Host's socket is untouched and still works.
        let path = first.path().to_path_buf();
        let server =
            tokio::spawn(async move { first.accept().await.unwrap().handshake().await.map(|_| ()) });
        connect(&path).await;
        server.await.unwrap().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn oversized_frame_is_rejected() {
        let dir = temp_dir();
        let l = Listener::bind(&dir).unwrap();
        let path = l.path().to_path_buf();
        let server = tokio::spawn(async move {
            let mut ws = l.accept().await.unwrap().handshake().await.unwrap();
            ws.next().await.unwrap().is_err()
        });
        let mut ws = connect(&path).await;
        let _ = ws.send(Message::binary(vec![0u8; MAX_FRAME + 1])).await;
        assert!(server.await.unwrap());
        let _ = fs::remove_dir_all(&dir);
    }
}
