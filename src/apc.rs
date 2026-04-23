use std::collections::HashMap;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use flate2::read::ZlibDecoder;
use std::io::Read;

#[derive(Debug, Clone)]
pub struct KittyImage {
    pub id: u32,
    pub format: u8,      // 24=RGB, 32=RGBA, 100=PNG
    pub pixel_w: u32,    // from s= (0 for PNG; browser reads from decoded image)
    pub pixel_h: u32,    // from v=
    pub cell_cols: u32,  // from c= (terminal columns the image should occupy)
    pub cell_rows: u32,  // from r= (terminal rows; 0 = auto)
    pub pixels: Vec<u8>,
    pub needs_ack: bool,
    pub is_delete: bool,
}

#[derive(PartialEq)]
enum ApcState {
    Normal,
    EscSeen,
    InApc,
    ApcMaybeEnd,
}

pub struct ApcInterceptor {
    state: ApcState,
    apc_buf: Vec<u8>,
    pass_buf: Vec<u8>,
    // partial image chunks: image_id → (accumulated pixels, last known metadata)
    pending: HashMap<u32, PendingImage>,
}

struct PendingImage {
    pixels: Vec<u8>,
    format: u8,
    pixel_w: u32,
    pixel_h: u32,
    cell_cols: u32,
    cell_rows: u32,
    needs_ack: bool,
}

impl ApcInterceptor {
    pub fn new() -> Self {
        ApcInterceptor {
            state: ApcState::Normal,
            apc_buf: Vec::new(),
            pass_buf: Vec::new(),
            pending: HashMap::new(),
        }
    }

    /// Feed raw PTY bytes. Returns (terminal_bytes, completed_images).
    pub fn feed(&mut self, bytes: &[u8]) -> (Vec<u8>, Vec<KittyImage>) {
        let mut images = Vec::new();

        for &b in bytes {
            match self.state {
                ApcState::Normal => {
                    if b == 0x1b {
                        self.state = ApcState::EscSeen;
                    } else if b == 0x9f {
                        // 8-bit APC introducer
                        self.state = ApcState::InApc;
                        self.apc_buf.clear();
                    } else {
                        self.pass_buf.push(b);
                    }
                }
                ApcState::EscSeen => {
                    if b == 0x5f {
                        // ESC _ → APC start
                        self.state = ApcState::InApc;
                        self.apc_buf.clear();
                    } else {
                        // Not APC — pass through
                        self.state = ApcState::Normal;
                        self.pass_buf.push(0x1b);
                        self.pass_buf.push(b);
                    }
                }
                ApcState::InApc => {
                    if b == 0x1b {
                        self.state = ApcState::ApcMaybeEnd;
                    } else if b == 0x9c {
                        // 8-bit ST
                        self.state = ApcState::Normal;
                        if let Some(img) = self.parse_apc() {
                            images.push(img);
                        }
                    } else {
                        self.apc_buf.push(b);
                    }
                }
                ApcState::ApcMaybeEnd => {
                    if b == 0x5c {
                        // ESC \ → ST, APC complete
                        self.state = ApcState::Normal;
                        if let Some(img) = self.parse_apc() {
                            images.push(img);
                        }
                    } else {
                        // false alarm
                        self.state = ApcState::InApc;
                        self.apc_buf.push(0x1b);
                        self.apc_buf.push(b);
                    }
                }
            }
        }

        let out = std::mem::take(&mut self.pass_buf);
        (out, images)
    }

    fn parse_apc(&mut self) -> Option<KittyImage> {
        // kitty graphics APC starts with 'G'
        if self.apc_buf.first() != Some(&b'G') {
            // Not kitty graphics — pass APC through as terminal bytes
            let mut passthrough = Vec::with_capacity(2 + self.apc_buf.len() + 2);
            passthrough.push(0x1b);
            passthrough.push(0x5f);
            passthrough.extend_from_slice(&self.apc_buf);
            passthrough.push(0x1b);
            passthrough.push(0x5c);
            self.pass_buf.extend_from_slice(&passthrough);
            self.apc_buf.clear();
            return None;
        }

        let payload = std::mem::take(&mut self.apc_buf);
        let payload = &payload[1..];

        let (control, b64_data) = match payload.iter().position(|&b| b == b';') {
            Some(i) => (&payload[..i], &payload[i + 1..]),
            None => (payload, &b""[..]),
        };

        let ctrl_str = std::str::from_utf8(control).unwrap_or("");
        let mut action = b't';
        let mut format: u8 = 32;
        let mut image_id: u32 = 0;
        let mut pixel_w: u32 = 0;
        let mut pixel_h: u32 = 0;
        let mut cell_cols: u32 = 0;  // c= param: terminal columns image occupies
        let mut cell_rows: u32 = 0;  // r= param: terminal rows image occupies (0=auto)
        let mut more = false;
        let mut quiet: u8 = 0;
        let mut compressed = false;

        for kv in ctrl_str.split(',') {
            let mut parts = kv.splitn(2, '=');
            let key = parts.next().unwrap_or("").trim();
            let val = parts.next().unwrap_or("").trim();
            match key {
                "a" => action = val.bytes().next().unwrap_or(b't'),
                "f" => format = val.parse().unwrap_or(32),
                "i" => image_id = val.parse().unwrap_or(0),
                "s" | "w" => pixel_w = val.parse().unwrap_or(0),
                "v" | "h" => pixel_h = val.parse().unwrap_or(0),
                "c" => cell_cols = val.parse().unwrap_or(0),
                "r" => cell_rows = val.parse().unwrap_or(0),
                "m" => more = val == "1",
                "q" => quiet = val.parse().unwrap_or(0),
                "o" => compressed = val == "z",
                _ => {}
            }
        }

        // delete action
        if action == b'd' {
            self.pending.remove(&image_id);
            return Some(KittyImage {
                id: image_id,
                format,
                pixel_w: 0,
                pixel_h: 0,
                cell_cols: 0,
                cell_rows: 0,
                pixels: Vec::new(),
                needs_ack: quiet < 2,
                is_delete: true,
            });
        }

        // decode base64 payload
        let decoded = B64.decode(b64_data).unwrap_or_default();
        let pixel_bytes = if compressed {
            let mut out = Vec::new();
            let _ = ZlibDecoder::new(decoded.as_slice()).read_to_end(&mut out);
            out
        } else {
            decoded
        };

        // accumulate multi-chunk images; needs_ack is taken from the FIRST chunk only
        // (subsequent chunks often omit q=, defaulting to quiet=0 which would be wrong)
        let entry = self.pending.entry(image_id).or_insert(PendingImage {
            pixels: Vec::new(),
            format,
            pixel_w,
            pixel_h,
            cell_cols,
            cell_rows,
            needs_ack: quiet < 2,
        });
        // update metadata from first chunk only (subsequent chunks only carry pixel data)
        if pixel_w > 0 { entry.pixel_w = pixel_w; }
        if pixel_h > 0 { entry.pixel_h = pixel_h; }
        if cell_cols > 0 { entry.cell_cols = cell_cols; }
        if cell_rows > 0 { entry.cell_rows = cell_rows; }
        // format comes from the first chunk only; never overwrite with the default
        // (continuation chunks omit f=, so format would reset to the default 32)
        entry.pixels.extend_from_slice(&pixel_bytes);

        if more {
            return None;
        }

        // last chunk — emit the complete image
        let finished = self.pending.remove(&image_id)?;

        // Guard: if there's no pixel data this is likely an ACK echo or malformed
        // sequence — drop it silently rather than triggering another ACK
        if finished.pixels.is_empty() && finished.pixel_w == 0 {
            return None;
        }

        Some(KittyImage {
            id: image_id,
            format: finished.format,
            pixel_w: finished.pixel_w,
            pixel_h: finished.pixel_h,
            cell_cols: finished.cell_cols,
            cell_rows: finished.cell_rows,
            pixels: finished.pixels,
            needs_ack: finished.needs_ack,
            is_delete: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_apc(payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0x1b, 0x5f];
        v.extend_from_slice(payload);
        v.push(0x1b);
        v.push(0x5c);
        v
    }

    #[test]
    fn passthrough_normal_bytes() {
        let mut ic = ApcInterceptor::new();
        let (out, imgs) = ic.feed(b"hello world");
        assert_eq!(out, b"hello world");
        assert!(imgs.is_empty());
    }

    #[test]
    fn strips_apc_from_output() {
        let mut ic = ApcInterceptor::new();
        let mut input = b"before".to_vec();
        // minimal kitty APC with format 32, no actual pixel data
        let apc = make_apc(b"Ga=t,f=32,i=1,s=1,v=1,q=2;AQID");
        input.extend_from_slice(&apc);
        input.extend_from_slice(b"after");
        let (out, imgs) = ic.feed(&input);
        assert_eq!(out, b"beforeafter");
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].id, 1);
    }

    #[test]
    fn non_kitty_apc_passed_through() {
        let mut ic = ApcInterceptor::new();
        let apc = make_apc(b"something non-kitty");
        let (out, imgs) = ic.feed(&apc);
        assert!(!out.is_empty());
        assert!(imgs.is_empty());
    }

    #[test]
    fn delete_action() {
        let mut ic = ApcInterceptor::new();
        let apc = make_apc(b"Ga=d,i=42");
        let (_, imgs) = ic.feed(&apc);
        assert_eq!(imgs.len(), 1);
        assert!(imgs[0].is_delete);
        assert_eq!(imgs[0].id, 42);
    }
}
