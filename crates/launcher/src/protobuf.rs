//! The part of the protobuf wire format that the elephant client needs:
//! numbers and strings, written in order and read field by field. By hand,
//! since the generator and its library are nine crates to compile for a few
//! small messages.

/// A field as it is on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field<'a> {
    /// An integer, an enum or a bool.
    Number(u64),
    /// A string, bytes or a message inside this one.
    Bytes(&'a [u8]),
    /// A fixed-size number, which none of our messages has.
    Fixed,
}

impl Field<'_> {
    /// The text of a string field. What is not UTF-8 becomes `U+FFFD`.
    pub fn text(self) -> String {
        match self {
            Field::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        }
    }

    /// The value of an `int32` field, which is on the wire as 64 bits.
    pub fn int32(self) -> i32 {
        match self {
            Field::Number(v) => v as i32,
            _ => 0,
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(buf: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        v |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            return Some(v);
        }
    }
    None
}

pub fn put_number(out: &mut Vec<u8>, field: u64, v: u64) {
    put_varint(out, field << 3);
    put_varint(out, v);
}

pub fn put_str(out: &mut Vec<u8>, field: u64, s: &str) {
    put_varint(out, (field << 3) | 2);
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// Every field of a message, with its number, in the order of the wire.
/// `None` for bytes that are not a message.
pub fn fields(mut buf: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut out = Vec::new();
    while !buf.is_empty() {
        let key = get_varint(&mut buf)?;
        let value = match key & 7 {
            0 => Field::Number(get_varint(&mut buf)?),
            1 => {
                buf = buf.get(8..)?;
                Field::Fixed
            }
            5 => {
                buf = buf.get(4..)?;
                Field::Fixed
            }
            2 => {
                let len = usize::try_from(get_varint(&mut buf)?).ok()?;
                let (bytes, rest) = buf.split_at_checked(len)?;
                buf = rest;
                Field::Bytes(bytes)
            }
            _ => return None,
        };
        out.push((key >> 3, value));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let mut out = Vec::new();
        put_number(&mut out, 1, 0);
        put_number(&mut out, 2, 300);
        put_str(&mut out, 3, "å");
        put_number(&mut out, 4, -1i64 as u64);
        assert_eq!(out[..5], [0x08, 0, 0x10, 0xac, 0x02]);
        let read = fields(&out).unwrap();
        assert_eq!(read[1], (2, Field::Number(300)));
        assert_eq!(read[2].1.text(), "å");
        assert_eq!((read[3].0, read[3].1.int32()), (4, -1));
    }

    #[test]
    fn a_fixed_number_is_stepped_over() {
        let read = fields(&[0x09, 1, 2, 3, 4, 5, 6, 7, 8, 0x15, 1, 2, 3, 4, 0x18, 7]).unwrap();
        assert_eq!(
            read,
            [(1, Field::Fixed), (2, Field::Fixed), (3, Field::Number(7))]
        );
    }

    #[test]
    fn a_message_cut_short_is_no_message() {
        let mut out = Vec::new();
        put_str(&mut out, 1, "hello");
        put_number(&mut out, 2, 300);
        for end in 1..out.len() {
            // Cut between the fields it is a shorter message.
            assert_eq!(fields(&out[..end]).is_some(), end == 7, "cut at {end}");
        }
        // A number that never ends, a length past the end, a group.
        assert!(
            fields(&[
                0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff
            ])
            .is_none()
        );
        assert!(fields(&[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]).is_none());
        assert!(fields(&[0x0b]).is_none());
    }
}
