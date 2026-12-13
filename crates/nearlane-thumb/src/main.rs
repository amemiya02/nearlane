//! Standalone short-lived `nearlane-thumb` subprocess invoked by `nearlaned` (§4.1, §6.6).
//! Reads at most 32 KiB JPEG from stdin, decodes with strict bounds, writes `u16 w | u16 h | RGBA` to stdout.

use std::io::{self, Read, Write};
use std::process::ExitCode;

use nearlane_proto::MAX_PREVIEW_JPEG_BYTES;
use nearlane_thumb::decode_jpeg_bounded;

fn main() -> ExitCode {
    let mut input = Vec::new();
    let max_read = (MAX_PREVIEW_JPEG_BYTES + 1) as u64;
    if io::stdin().take(max_read).read_to_end(&mut input).is_err() {
        return ExitCode::FAILURE;
    }
    match decode_jpeg_bounded(&input) {
        Ok(decoded) => {
            let mut stdout = io::stdout().lock();
            if stdout.write_all(&decoded.width.to_le_bytes()).is_err()
                || stdout.write_all(&decoded.height.to_le_bytes()).is_err()
                || stdout.write_all(&decoded.rgba).is_err()
            {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::FAILURE,
    }
}
