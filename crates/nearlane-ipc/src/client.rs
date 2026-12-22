use std::path::{Path, PathBuf};

use nearlane_core::{ApiError, ErrorCode, Request, Snapshot};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[cfg(unix)]
type Stream = tokio::net::UnixStream;
#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;

pub struct Client {
    stream: BufReader<Stream>,
    endpoint: PathBuf,
}

impl Client {
    pub async fn connect(endpoint: &Path) -> Result<Self, ApiError> {
        let stream = open(endpoint).await.map_err(|err| ApiError::new(ErrorCode::NotRunning, err.to_string()))?;
        Ok(Self { stream: BufReader::new(stream), endpoint: endpoint.to_owned() })
    }

    /// Connect again, for example after giving up on a call.
    pub async fn reconnect(&mut self) -> Result<(), ApiError> {
        *self = Self::connect(&self.endpoint).await?;
        Ok(())
    }

    pub async fn call(&mut self, request: &Request) -> Result<Value, ApiError> {
        let mut line = serde_json::to_vec(request).map_err(invalid)?;
        line.push(b'\n');
        let mut reply = Vec::new();
        let exchange = async {
            self.stream.write_all(&line).await?;
            self.stream.flush().await?;
            self.stream.read_until(b'\n', &mut reply).await
        };
        match exchange.await {
            // Versions up to 0.1.4 spoke another language and hang up.
            Ok(0) => Err(ApiError::new(ErrorCode::VersionMismatch, "the background service did not understand")),
            Err(err) => Err(ApiError::new(ErrorCode::NotRunning, err.to_string())),
            Ok(_) => {
                let mut reply: Value = serde_json::from_slice(&reply).map_err(invalid)?;
                match reply.get_mut("error") {
                    Some(error) => Err(serde_json::from_value(error.take()).map_err(invalid)?),
                    None => Ok(reply["ok"].take()),
                }
            }
        }
    }

    /// The current state, or the next one after `revision`.
    pub async fn snapshot(&mut self, after: Option<u64>) -> Result<Snapshot, ApiError> {
        let request = after.map_or(Request::Snapshot, |revision| Request::Wait { revision });
        serde_json::from_value(self.call(&request).await?).map_err(invalid)
    }
}

fn invalid(err: serde_json::Error) -> ApiError {
    ApiError::new(ErrorCode::Internal, err.to_string())
}

#[cfg(unix)]
async fn open(endpoint: &Path) -> std::io::Result<Stream> {
    let stream = Stream::connect(endpoint).await?;
    match crate::is_same_user(&stream) {
        true => Ok(stream),
        false => Err(std::io::Error::other("the service belongs to another user")),
    }
}

#[cfg(windows)]
async fn open(endpoint: &Path) -> std::io::Result<Stream> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut attempts = 0;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 50 => attempts += 1,
            result => return result,
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}
