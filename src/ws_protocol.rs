// Binary WebSocket protocol.
//
// Server → client leading byte:
//   0x01  TermData  – raw PTY bytes (APC stripped)
//   0x02  ImageFrame – kitty image pixels
//   0x03  ImageDelete – remove an image by id
//
// Client → server leading byte:
//   0x01  Input  – key bytes to write to PTY
//   0x02  Resize – new cols/rows

/// ImageFrame payload layout (big-endian, after the tag byte):
///   [4B id] [1B format: 24=RGB 32=RGBA 100=PNG] [4B pixel_w] [4B pixel_h]
///   [4B cell_cols] [4B cell_rows] [N bytes pixels]
/// Position is determined by the cursor location in xterm.js at time of receipt.
/// cell_cols/cell_rows are the terminal cell dimensions the image should occupy.
pub fn encode_term_data(data: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(1 + data.len());
    buf.push(0x01);
    buf.extend_from_slice(data);
    buf
}

pub fn encode_image_frame(
    id: u32,
    format: u8,
    pixel_w: u32,
    pixel_h: u32,
    cell_cols: u32,
    cell_rows: u32,
    pixels: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(1 + 4 + 1 + 4 * 4 + pixels.len());
    buf.push(0x02);
    buf.extend_from_slice(&id.to_be_bytes());
    buf.push(format);
    buf.extend_from_slice(&pixel_w.to_be_bytes());
    buf.extend_from_slice(&pixel_h.to_be_bytes());
    buf.extend_from_slice(&cell_cols.to_be_bytes());
    buf.extend_from_slice(&cell_rows.to_be_bytes());
    buf.extend_from_slice(pixels);
    buf
}

pub fn encode_image_delete(id: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(5);
    buf.push(0x03);
    buf.extend_from_slice(&id.to_be_bytes());
    buf
}

pub enum ClientMsg {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Unknown,
}

pub fn decode_client_msg(data: &[u8]) -> ClientMsg {
    if data.is_empty() {
        return ClientMsg::Unknown;
    }
    match data[0] {
        0x01 => ClientMsg::Input(data[1..].to_vec()),
        0x02 if data.len() >= 5 => {
            let cols = u16::from_be_bytes([data[1], data[2]]);
            let rows = u16::from_be_bytes([data[3], data[4]]);
            ClientMsg::Resize { cols, rows }
        }
        _ => ClientMsg::Unknown,
    }
}
