use anyhow::{anyhow, Result};
use deckcast_protocol::{ControlMessage, MAX_CONTROL_FRAME_BYTES};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub async fn send_control_msg<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &ControlMessage,
) -> Result<()> {
    let framed = msg.encode_framed()?;
    writer.write_all(&framed).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn recv_control_msg<R: AsyncRead + Unpin>(reader: &mut R) -> Result<ControlMessage> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_CONTROL_FRAME_BYTES {
        return Err(anyhow!("invalid control frame length: {len}"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(ControlMessage::decode_payload(&payload)?)
}
