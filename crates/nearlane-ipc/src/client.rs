//! Local IPC Client over Unix Domain Socket (macOS/Linux) or Named Pipe (Windows) (§4.4).

use std::path::Path;

use nearlane_proto::{MAX_CONTROL_FRAME_BYTES, read_envelope_async};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use crate::IpcError;
use crate::protocol::{
    IPC_MAJOR, IPC_MINOR, IpcEventEnvelope, IpcHello, IpcRequest, IpcResponse, decode_ipc_event,
    decode_ipc_hello, decode_ipc_response, encode_ipc_hello, encode_ipc_request, ipc_frame_type,
};

#[cfg(unix)]
type PlatformStream = tokio::net::UnixStream;

#[cfg(windows)]
type PlatformStream = tokio::net::windows::named_pipe::NamedPipeClient;

pub struct IpcClient {
    stream: PlatformStream,
    pub server_major: u16,
    pub server_minor: u16,
}

impl IpcClient {
    pub async fn connect(endpoint: &Path, client_name: &str) -> Result<Self, IpcError> {
        Self::connect_with_version(endpoint, client_name, IPC_MAJOR, IPC_MINOR).await
    }

    pub async fn connect_with_version(
        endpoint: &Path,
        client_name: &str,
        major: u16,
        minor: u16,
    ) -> Result<Self, IpcError> {
        #[cfg(unix)]
        let stream = tokio::net::UnixStream::connect(endpoint).await?;

        #[cfg(windows)]
        let stream = {
            const ERROR_PIPE_BUSY: i32 = 231;
            let mut attempt = 0u32;
            loop {
                match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
                    Ok(s) => break s,
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 15 => {
                        attempt += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };

        Self::handshake(stream, client_name, major, minor).await
    }

    async fn handshake(
        mut stream: PlatformStream,
        client_name: &str,
        major: u16,
        minor: u16,
    ) -> Result<Self, IpcError> {
        let hello = IpcHello {
            ipc_major: major,
            ipc_minor: minor,
            client_name: client_name.to_string(),
        };
        stream.write_all(&encode_ipc_hello(&hello)?).await?;

        let raw = read_envelope_async(&mut stream, MAX_CONTROL_FRAME_BYTES)
            .await?
            .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
        if raw.frame_type != ipc_frame_type::HELLO {
            return Err(IpcError::Rpc("expected IpcHello from daemon".into()));
        }
        let srv = decode_ipc_hello(&raw)?;
        Ok(Self {
            stream,
            server_major: srv.ipc_major,
            server_minor: srv.ipc_minor,
        })
    }

    pub async fn call(&mut self, req: &IpcRequest) -> Result<IpcResponse, IpcError> {
        call_over_stream(&mut self.stream, req).await
    }

    pub async fn next_event(&mut self) -> Result<Option<IpcEventEnvelope>, IpcError> {
        let Some(raw) = read_envelope_async(&mut self.stream, MAX_CONTROL_FRAME_BYTES).await?
        else {
            return Ok(None);
        };
        if raw.frame_type == ipc_frame_type::EVENT {
            Ok(Some(decode_ipc_event(&raw)?))
        } else {
            Ok(None)
        }
    }
}

async fn call_over_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    req: &IpcRequest,
) -> Result<IpcResponse, IpcError> {
    stream.write_all(&encode_ipc_request(req)?).await?;
    let raw = read_envelope_async(stream, MAX_CONTROL_FRAME_BYTES)
        .await?
        .ok_or(nearlane_proto::ProtoError::UnexpectedEof)?;
    if raw.frame_type != ipc_frame_type::RESPONSE {
        return Err(IpcError::Rpc(format!(
            "unexpected IPC frame type 0x{:x}",
            raw.frame_type
        )));
    }
    Ok(decode_ipc_response(&raw)?)
}
