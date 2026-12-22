use std::path::{Path, PathBuf};
use std::sync::Arc;

use nearlane_core::{ApiError, Engine, ErrorCode};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::MAX_REQUEST_BYTES;

/// Listens at an endpoint until dropped.
pub struct Server {
    #[cfg(unix)]
    listener: tokio::net::UnixListener,
    #[cfg(windows)]
    next: tokio::net::windows::named_pipe::NamedPipeServer,
    endpoint: PathBuf,
}

fn already_running() -> ApiError {
    ApiError::new(ErrorCode::AlreadyRunning, "another instance listens at the same place")
}

async fn serve(stream: impl AsyncRead + AsyncWrite + Unpin, engine: Arc<Engine>) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut stream).take(MAX_REQUEST_BYTES).read_until(b'\n', &mut line).await?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Ok(());
        }
        let mut reply = engine.call_json(&line).await;
        reply.push(b'\n');
        stream.write_all(&reply).await?;
        stream.flush().await?;
    }
}

/// `clients` ends them all together with the server.
fn add_client(
    clients: &mut JoinSet<()>,
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    engine: Arc<Engine>,
) {
    while clients.try_join_next().is_some() {}
    clients.spawn(async move {
        if let Err(err) = serve(stream, engine).await {
            debug!("an app disconnected: {err}");
        }
    });
}

#[cfg(unix)]
impl Server {
    pub fn bind(endpoint: &Path) -> Result<Self, ApiError> {
        use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};

        if let Some(folder) = endpoint.parent() {
            let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
            // Its owner could swap the socket.
            if ![0, crate::user_id()].contains(&folder.metadata()?.uid()) {
                let detail = format!("{} belongs to another user", folder.display());
                return Err(ApiError::new(ErrorCode::InvalidRequest, detail));
            }
        }
        if std::os::unix::net::UnixStream::connect(endpoint).is_ok() {
            return Err(already_running());
        }
        // Nobody answers, so this was left behind by a crash.
        if endpoint.symlink_metadata().is_ok_and(|meta| meta.file_type().is_socket()) {
            std::fs::remove_file(endpoint)?;
        }
        let listener = tokio::net::UnixListener::bind(endpoint)?;
        std::fs::set_permissions(endpoint, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self { listener, endpoint: endpoint.to_owned() })
    }

    pub async fn run(self, engine: Arc<Engine>) {
        let mut clients = JoinSet::new();
        loop {
            match self.listener.accept().await {
                Ok((stream, _)) => {
                    if crate::is_same_user(&stream) {
                        add_client(&mut clients, stream, Arc::clone(&engine));
                    } else {
                        warn!("turned away an app of another user");
                    }
                }
                Err(err) => {
                    warn!("could not accept an app: {err}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    }
}

#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

#[cfg(windows)]
impl Server {
    pub fn bind(endpoint: &Path) -> Result<Self, ApiError> {
        // Fails if somebody else already owns this name, so nobody can pose as the service.
        let next = Self::pipe(endpoint, true).map_err(|_| already_running())?;
        Ok(Self { next, endpoint: endpoint.to_owned() })
    }

    fn pipe(endpoint: &Path, first: bool) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
        tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create(endpoint)
    }

    pub async fn run(mut self, engine: Arc<Engine>) {
        let mut clients = JoinSet::new();
        loop {
            let connected = self.next.connect().await;
            let next = loop {
                match Self::pipe(&self.endpoint, false) {
                    Ok(next) => break next,
                    Err(err) => warn!("could not listen for apps: {err}"),
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            };
            let stream = std::mem::replace(&mut self.next, next);
            if connected.is_ok() {
                add_client(&mut clients, stream, Arc::clone(&engine));
            }
        }
    }
}
