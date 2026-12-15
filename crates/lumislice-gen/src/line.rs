use lumislice_gen_protocol::MAX_LINE_BYTES;
use std::io::{self, Read};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LineRead {
    Line(Vec<u8>),
    Oversized,
    Eof,
}

pub(crate) fn read_line(reader: &mut impl Read) -> io::Result<LineRead> {
    let mut line = Vec::with_capacity(1024);
    let mut oversized = false;
    let mut byte = [0_u8; 1];
    loop {
        let count = reader.read(&mut byte)?;
        if count == 0 {
            return if line.is_empty() && !oversized {
                Ok(LineRead::Eof)
            } else if oversized {
                Ok(LineRead::Oversized)
            } else {
                Ok(LineRead::Line(line))
            };
        }
        if byte[0] == b'\n' {
            return if oversized {
                Ok(LineRead::Oversized)
            } else {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                Ok(LineRead::Line(line))
            };
        }
        if !oversized {
            if line.len() == MAX_LINE_BYTES {
                oversized = true;
                line.clear();
            } else {
                line.push(byte[0]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Fragments {
        bytes: Cursor<Vec<u8>>,
        size: usize,
    }

    impl Read for Fragments {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let size = self.size.min(buffer.len());
            self.bytes.read(&mut buffer[..size])
        }
    }

    #[test]
    fn accepts_fragmented_and_crlf_lines() {
        let mut input = Fragments {
            bytes: Cursor::new(b"first\r\nsecond".to_vec()),
            size: 1,
        };
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(b"first".to_vec()));
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(b"second".to_vec()));
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Eof);
    }

    #[test]
    fn preserves_coalesced_lines_for_the_next_read() {
        let mut input = Cursor::new(b"first\nsecond\nthird\n".to_vec());
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(b"first".to_vec()));
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(b"second".to_vec()));
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(b"third".to_vec()));
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Eof);
    }

    #[test]
    fn discards_oversized_line_and_recovers_at_newline() {
        let mut bytes = vec![b'x'; MAX_LINE_BYTES + 20];
        bytes.extend_from_slice(b"\nok\n");
        let mut input = Cursor::new(bytes);
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Oversized);
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(b"ok".to_vec()));
    }

    #[test]
    fn permits_exactly_one_mib() {
        let mut bytes = vec![b'x'; MAX_LINE_BYTES];
        bytes.push(b'\n');
        let mut input = Cursor::new(bytes);
        assert_eq!(read_line(&mut input).unwrap(), LineRead::Line(vec![b'x'; MAX_LINE_BYTES]));
    }
}
