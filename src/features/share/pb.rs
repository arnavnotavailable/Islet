//! Minimal protobuf wire codec plus the handful of Quick Share messages we
//! speak. Field numbers come from Google's open `.proto` files (Apache-2.0):
//! `offline_wire_formats.proto`, `wire_format.proto`, `ukey.proto`,
//! `securemessage.proto` and `device_to_device_messages.proto`.
//!
//! Decoding is lenient (unknown fields are skipped); encoding writes only
//! what the protocol needs.

// ---------------------------------------------------------------------------
// Wire format
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct W(pub Vec<u8>);

impl W {
    pub fn new() -> Self {
        W(Vec::new())
    }

    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }

    fn tag(&mut self, field: u32, wire: u8) {
        self.varint(((field as u64) << 3) | wire as u64);
    }

    pub fn uint(&mut self, field: u32, v: u64) -> &mut Self {
        self.tag(field, 0);
        self.varint(v);
        self
    }

    pub fn int(&mut self, field: u32, v: i64) -> &mut Self {
        self.uint(field, v as u64)
    }

    pub fn bytes(&mut self, field: u32, b: &[u8]) -> &mut Self {
        self.tag(field, 2);
        self.varint(b.len() as u64);
        self.0.extend_from_slice(b);
        self
    }

    pub fn msg(&mut self, field: u32, m: &W) -> &mut Self {
        self.bytes(field, &m.0)
    }

    pub fn done(&self) -> Vec<u8> {
        self.0.clone()
    }
}

#[derive(Clone, Copy, Debug)]
pub enum V<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

impl<'a> V<'a> {
    pub fn int(self) -> u64 {
        match self {
            V::Int(v) => v,
            V::Bytes(_) => 0,
        }
    }

    pub fn bytes(self) -> &'a [u8] {
        match self {
            V::Bytes(b) => b,
            V::Int(_) => &[],
        }
    }
}

/// Iterates `(field, value)` pairs. Stops at the first malformed byte, so a
/// truncated message yields whatever parsed cleanly before it.
pub struct Fields<'a> {
    buf: &'a [u8],
}

pub fn fields(buf: &[u8]) -> Fields<'_> {
    Fields { buf }
}

fn read_varint(buf: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for i in 0..10 {
        let b = *buf.get(i)?;
        v |= ((b & 0x7f) as u64) << (7 * i);
        if b & 0x80 == 0 {
            *buf = &buf[i + 1..];
            return Some(v);
        }
    }
    None
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u32, V<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.buf.is_empty() {
            return None;
        }
        let key = read_varint(&mut self.buf)?;
        let field = (key >> 3) as u32;
        match key & 7 {
            0 => Some((field, V::Int(read_varint(&mut self.buf)?))),
            1 => {
                let (_, rest) = self.buf.split_at_checked(8)?;
                self.buf = rest;
                Some((field, V::Int(0)))
            }
            2 => {
                let n = read_varint(&mut self.buf)? as usize;
                let (b, rest) = self.buf.split_at_checked(n)?;
                self.buf = rest;
                Some((field, V::Bytes(b)))
            }
            5 => {
                let (_, rest) = self.buf.split_at_checked(4)?;
                self.buf = rest;
                Some((field, V::Int(0)))
            }
            _ => {
                self.buf = &[];
                None
            }
        }
    }
}

/// First value of `field`, if present.
fn get<'a>(buf: &'a [u8], field: u32) -> Option<V<'a>> {
    fields(buf).find(|(f, _)| *f == field).map(|(_, v)| v)
}

fn get_bytes(buf: &[u8], field: u32) -> Option<&[u8]> {
    match get(buf, field)? {
        V::Bytes(b) => Some(b),
        V::Int(_) => None,
    }
}

fn get_int(buf: &[u8], field: u32) -> Option<u64> {
    match get(buf, field)? {
        V::Int(v) => Some(v),
        V::Bytes(_) => None,
    }
}

fn string(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

// ---------------------------------------------------------------------------
// Nearby Connections (offline_wire_formats.proto)
// ---------------------------------------------------------------------------

pub mod off {
    use super::*;

    // V1Frame.FrameType
    pub const CONNECTION_REQUEST: u64 = 1;
    pub const CONNECTION_RESPONSE: u64 = 2;
    pub const PAYLOAD_TRANSFER: u64 = 3;
    pub const KEEP_ALIVE: u64 = 5;
    pub const DISCONNECTION: u64 = 6;

    /// A decoded OfflineFrame: its V1 type and the raw body of the matching
    /// sub-message.
    pub struct Frame<'a> {
        pub kind: u64,
        pub body: &'a [u8],
    }

    pub fn decode(buf: &[u8]) -> Option<Frame<'_>> {
        let v1 = get_bytes(buf, 2)?;
        let kind = get_int(v1, 1)?;
        let field = match kind {
            CONNECTION_REQUEST => 2,
            CONNECTION_RESPONSE => 3,
            PAYLOAD_TRANSFER => 4,
            KEEP_ALIVE => 6,
            DISCONNECTION => 7,
            _ => 0,
        };
        let body = if field == 0 { &[][..] } else { get_bytes(v1, field).unwrap_or(&[]) };
        Some(Frame { kind, body })
    }

    fn wrap(kind: u64, field: u32, body: &W) -> Vec<u8> {
        let mut v1 = W::new();
        v1.uint(1, kind).msg(field, body);
        let mut f = W::new();
        f.uint(1, 1).msg(2, &v1);
        f.done()
    }

    /// ConnectionRequest -> remote device name, from `endpoint_info`.
    pub fn parse_connection_request(body: &[u8]) -> Option<(String, u8)> {
        let info = get_bytes(body, 6)?;
        // [flags][16 random][name len][name...]
        if info.len() < 18 {
            return None;
        }
        let kind = (info[0] >> 1) & 7;
        let n = info[17] as usize;
        let name = info.get(18..18 + n)?;
        Some((string(name), kind))
    }

    /// ConnectionResponse(ACCEPT) advertising Windows as our OS.
    pub fn connection_response_accept() -> Vec<u8> {
        let mut os = W::new();
        os.uint(1, 3); // WINDOWS
        let mut r = W::new();
        r.uint(3, 1).msg(4, &os); // response = ACCEPT
        wrap(CONNECTION_RESPONSE, 3, &r)
    }

    /// True if the phone's ConnectionResponse says REJECT.
    pub fn connection_response_rejected(body: &[u8]) -> bool {
        get_int(body, 3) == Some(2)
    }

    pub fn keep_alive_is_ack(body: &[u8]) -> bool {
        get_int(body, 1) == Some(1)
    }

    pub fn keep_alive(ack: bool) -> Vec<u8> {
        let mut k = W::new();
        k.uint(1, ack as u64);
        wrap(KEEP_ALIVE, 6, &k)
    }

    pub fn disconnection() -> Vec<u8> {
        wrap(DISCONNECTION, 7, &W::new())
    }

    pub struct Header {
        pub id: i64,
        pub kind: u64, // 1 BYTES, 2 FILE, 3 STREAM
    }

    pub struct Chunk<'a> {
        pub flags: u64,
        pub offset: i64,
        pub body: &'a [u8],
    }

    pub struct Transfer<'a> {
        pub header: Header,
        pub chunk: Option<Chunk<'a>>,
    }

    pub fn parse_payload_transfer(body: &[u8]) -> Option<Transfer<'_>> {
        // PacketType 1 = DATA; control and ack packets carry no payload.
        let h = get_bytes(body, 2)?;
        let header = Header {
            id: get_int(h, 1).unwrap_or(0) as i64,
            kind: get_int(h, 2).unwrap_or(0),
        };
        let chunk = get_bytes(body, 3).map(|c| Chunk {
            flags: get_int(c, 1).unwrap_or(0),
            offset: get_int(c, 2).unwrap_or(0) as i64,
            body: get_bytes(c, 3).unwrap_or(&[]),
        });
        Some(Transfer { header, chunk })
    }

    /// A DATA PayloadTransfer frame: one chunk of payload `id`.
    /// `kind` is the PayloadType (1 BYTES, 2 FILE).
    pub fn payload_chunk(id: i64, kind: u64, total: i64, offset: i64, last: bool, body: &[u8]) -> Vec<u8> {
        let mut h = W::new();
        h.int(1, id).uint(2, kind).int(3, total);
        let mut c = W::new();
        c.uint(1, last as u64).int(2, offset).bytes(3, body);
        let mut t = W::new();
        t.uint(1, 1).msg(2, &h).msg(3, &c);
        wrap(PAYLOAD_TRANSFER, 4, &t)
    }

    pub fn bytes_payload_chunk(id: i64, total: i64, offset: i64, last: bool, body: &[u8]) -> Vec<u8> {
        payload_chunk(id, 1, total, offset, last, body)
    }
}

// ---------------------------------------------------------------------------
// UKEY2 (ukey.proto) and SecureMessage
// ---------------------------------------------------------------------------

pub mod ukey {
    use super::*;

    pub const CLIENT_INIT: u64 = 2;
    pub const SERVER_INIT: u64 = 3;
    pub const CLIENT_FINISH: u64 = 4;
    pub const P256_SHA512: u64 = 100;

    pub struct Message<'a> {
        pub kind: u64,
        pub data: &'a [u8],
    }

    pub fn decode(buf: &[u8]) -> Message<'_> {
        Message { kind: get_int(buf, 1).unwrap_or(0), data: get_bytes(buf, 2).unwrap_or(&[]) }
    }

    pub fn message(kind: u64, data: &[u8]) -> Vec<u8> {
        let mut w = W::new();
        w.uint(1, kind).bytes(2, data);
        w.done()
    }

    pub struct ClientInit<'a> {
        pub version: u64,
        pub random_len: usize,
        pub p256_commitment: Option<&'a [u8]>,
        pub next_protocol: String,
    }

    pub fn parse_client_init(buf: &[u8]) -> ClientInit<'_> {
        let mut c = ClientInit { version: 0, random_len: 0, p256_commitment: None, next_protocol: String::new() };
        for (f, v) in fields(buf) {
            match f {
                1 => c.version = v.int(),
                2 => c.random_len = v.bytes().len(),
                3 => {
                    let b = v.bytes();
                    if get_int(b, 1) == Some(P256_SHA512) {
                        c.p256_commitment = get_bytes(b, 2);
                    }
                }
                4 => c.next_protocol = string(v.bytes()),
                _ => {}
            }
        }
        c
    }

    /// GenericPublicKey { type = EC_P256, ec_p256_public_key { x, y } }, with
    /// x and y as signed big-endian integers (a leading 0 when the top bit is set).
    pub fn encode_public_key(x: &[u8; 32], y: &[u8; 32]) -> Vec<u8> {
        fn signed(v: &[u8; 32]) -> Vec<u8> {
            let mut o = Vec::with_capacity(33);
            if v[0] & 0x80 != 0 {
                o.push(0);
            }
            o.extend_from_slice(v);
            o
        }
        let mut ec = W::new();
        ec.bytes(1, &signed(x)).bytes(2, &signed(y));
        let mut k = W::new();
        k.uint(1, 1).msg(2, &ec);
        k.done()
    }

    /// Inverse of `encode_public_key`, tolerant of any integer width.
    pub fn decode_public_key(buf: &[u8]) -> Option<([u8; 32], [u8; 32])> {
        fn fix(v: &[u8]) -> Option<[u8; 32]> {
            let v = if v.len() > 32 {
                // Only a sign-extension zero may be dropped.
                let (extra, rest) = v.split_at(v.len() - 32);
                if extra.iter().any(|b| *b != 0) {
                    return None;
                }
                rest
            } else {
                v
            };
            let mut o = [0u8; 32];
            o[32 - v.len()..].copy_from_slice(v);
            Some(o)
        }
        let ec = get_bytes(buf, 2)?;
        Some((fix(get_bytes(ec, 1)?)?, fix(get_bytes(ec, 2)?)?))
    }

    pub fn server_init(random: &[u8], public_key: &[u8]) -> Vec<u8> {
        let mut w = W::new();
        w.uint(1, 1).bytes(2, random).uint(3, P256_SHA512).bytes(4, public_key);
        message(SERVER_INIT, &w.0)
    }

    /// Ukey2ClientFinished.public_key (a serialized GenericPublicKey).
    pub fn parse_client_finished(buf: &[u8]) -> Option<&[u8]> {
        get_bytes(buf, 1)
    }
}

pub mod secure {
    use super::*;

    pub struct Parsed<'a> {
        pub header_and_body: &'a [u8],
        pub signature: &'a [u8],
        pub iv: &'a [u8],
        pub body: &'a [u8],
    }

    pub fn parse(buf: &[u8]) -> Option<Parsed<'_>> {
        let hab = get_bytes(buf, 1)?;
        let sig = get_bytes(buf, 2)?;
        let header = get_bytes(hab, 1)?;
        let body = get_bytes(hab, 2)?;
        let iv = get_bytes(header, 5)?;
        Some(Parsed { header_and_body: hab, signature: sig, iv, body })
    }

    /// Returns `(header_and_body, SecureMessage)` given the ciphertext; the
    /// caller signs `header_and_body` first and passes the signature in.
    pub fn header_and_body(iv: &[u8], ciphertext: &[u8]) -> Vec<u8> {
        // GcmMetadata { type = DEVICE_TO_DEVICE_MESSAGE (13), version = 1 }
        let mut meta = W::new();
        meta.uint(1, 13).uint(2, 1);
        let mut h = W::new();
        h.uint(1, 1) // HMAC_SHA256
            .uint(2, 2) // AES_256_CBC
            .bytes(5, iv)
            .bytes(6, &meta.0);
        let mut hab = W::new();
        hab.msg(1, &h).bytes(2, ciphertext);
        hab.done()
    }

    pub fn secure_message(hab: &[u8], signature: &[u8]) -> Vec<u8> {
        let mut w = W::new();
        w.bytes(1, hab).bytes(2, signature);
        w.done()
    }

    /// DeviceToDeviceMessage { message, sequence_number }.
    pub fn d2d(message: &[u8], seq: i32) -> Vec<u8> {
        let mut w = W::new();
        w.bytes(1, message).int(2, seq as i64);
        w.done()
    }

    pub fn parse_d2d(buf: &[u8]) -> Option<(&[u8], i32)> {
        Some((get_bytes(buf, 1)?, get_int(buf, 2).unwrap_or(0) as i32))
    }
}

// ---------------------------------------------------------------------------
// Sharing layer (wire_format.proto)
// ---------------------------------------------------------------------------

pub mod share {
    use super::*;

    // V1Frame.FrameType
    pub const INTRODUCTION: u64 = 1;
    pub const PAIRED_KEY_ENCRYPTION: u64 = 3;
    pub const PAIRED_KEY_RESULT: u64 = 4;
    pub const CANCEL: u64 = 6;

    // ConnectionResponseFrame.Status
    pub const ACCEPT: u64 = 1;
    pub const REJECT: u64 = 2;
    pub const NOT_ENOUGH_SPACE: u64 = 3;
    pub const UNSUPPORTED_ATTACHMENT: u64 = 4;

    pub struct Frame<'a> {
        pub kind: u64,
        pub v1: &'a [u8],
    }

    pub fn decode(buf: &[u8]) -> Option<Frame<'_>> {
        let v1 = get_bytes(buf, 2)?;
        Some(Frame { kind: get_int(v1, 1)?, v1 })
    }

    fn frame(kind: u64, field: u32, body: &W) -> Vec<u8> {
        let mut v1 = W::new();
        v1.uint(1, kind).msg(field, body);
        let mut f = W::new();
        f.uint(1, 1).msg(2, &v1);
        f.done()
    }

    pub fn paired_key_encryption(signed_data: &[u8], secret_id_hash: &[u8]) -> Vec<u8> {
        let mut p = W::new();
        p.bytes(1, signed_data).bytes(2, secret_id_hash);
        frame(PAIRED_KEY_ENCRYPTION, 4, &p)
    }

    /// PairedKeyResult(UNABLE): we hold no contact certificates, so every
    /// sender is treated as a stranger and the user is asked.
    pub fn paired_key_result_unable() -> Vec<u8> {
        let mut p = W::new();
        p.uint(1, 3);
        frame(PAIRED_KEY_RESULT, 5, &p)
    }

    pub fn response(status: u64) -> Vec<u8> {
        let mut r = W::new();
        r.uint(1, status);
        frame(2, 3, &r)
    }

    pub struct FileMeta {
        pub name: String,
        pub payload_id: i64,
        pub size: i64,
    }

    pub struct TextMeta {
        pub title: String,
        pub kind: u64, // 1 TEXT, 2 URL, 3 ADDRESS, 4 PHONE_NUMBER
        pub payload_id: i64,
    }

    #[derive(Default)]
    pub struct Introduction {
        pub files: Vec<FileMeta>,
        pub texts: Vec<TextMeta>,
        pub wifi: usize,
    }

    pub fn parse_introduction(v1: &[u8]) -> Option<Introduction> {
        let intro = get_bytes(v1, 2)?;
        let mut out = Introduction::default();
        for (f, v) in fields(intro) {
            let b = v.bytes();
            match f {
                1 => out.files.push(FileMeta {
                    name: get_bytes(b, 1).map(string).unwrap_or_default(),
                    payload_id: get_int(b, 3).unwrap_or(0) as i64,
                    size: get_int(b, 4).unwrap_or(0) as i64,
                }),
                2 => out.texts.push(TextMeta {
                    title: get_bytes(b, 2).map(string).unwrap_or_default(),
                    kind: get_int(b, 3).unwrap_or(0),
                    payload_id: get_int(b, 4).unwrap_or(0) as i64,
                }),
                4 => out.wifi += 1,
                _ => {}
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_roundtrip() {
        let mut w = W::new();
        w.uint(1, 0).uint(2, 300).int(3, -1).bytes(4, b"hi");
        let got: Vec<_> = fields(&w.0).collect();
        assert_eq!(got.len(), 4);
        assert_eq!(got[1].1.int(), 300);
        assert_eq!(got[2].1.int(), u64::MAX);
        assert_eq!(got[3].1.bytes(), b"hi");
    }

    #[test]
    fn truncated_message_is_not_a_panic() {
        let mut w = W::new();
        w.bytes(1, &[7u8; 50]);
        for n in 0..w.0.len() {
            let _ = fields(&w.0[..n]).count();
        }
    }

    #[test]
    fn public_key_roundtrip_keeps_high_bit_and_leading_zero() {
        let mut x = [0u8; 32];
        x[0] = 0x80;
        x[31] = 5;
        let mut y = [0u8; 32];
        y[31] = 9; // leading zero bytes
        let enc = ukey::encode_public_key(&x, &y);
        assert_eq!(ukey::decode_public_key(&enc), Some((x, y)));
    }

    #[test]
    fn public_key_accepts_short_integers() {
        let mut ec = W::new();
        ec.bytes(1, &[1, 2, 3]).bytes(2, &[4]);
        let mut k = W::new();
        k.uint(1, 1).msg(2, &ec);
        let (x, y) = ukey::decode_public_key(&k.0).unwrap();
        assert_eq!(&x[29..], &[1, 2, 3]);
        assert_eq!(y[31], 4);
    }

    #[test]
    fn connection_request_name() {
        let mut info = vec![3 << 1];
        info.extend_from_slice(&[0u8; 16]);
        info.push(5);
        info.extend_from_slice(b"Pixel");
        let mut cr = W::new();
        cr.bytes(1, b"ABCD").bytes(6, &info);
        let mut v1 = W::new();
        v1.uint(1, off::CONNECTION_REQUEST).msg(2, &cr);
        let mut f = W::new();
        f.uint(1, 1).msg(2, &v1);
        let fr = off::decode(&f.0).unwrap();
        assert_eq!(fr.kind, off::CONNECTION_REQUEST);
        assert_eq!(off::parse_connection_request(fr.body), Some(("Pixel".to_string(), 3)));
    }
}
