use std::io::Read;
use std::io::Result as IoResult;
use std::sync::mpsc::channel;
use std::sync::mpsc::{Receiver, Sender};

/// A `Reader` that reads exactly the number of bytes from a sub-reader.
///
/// If the limit is reached, it returns EOF. If the limit is not reached
/// when the destructor is called, the remaining bytes will be read and
/// thrown away.
pub struct EqualReader<R>
where
    R: Read,
{
    reader: R,
    size: usize,
    last_read_signal: Sender<IoResult<()>>,
}

impl<R> EqualReader<R>
where
    R: Read,
{
    pub fn new(reader: R, size: usize) -> (EqualReader<R>, Receiver<IoResult<()>>) {
        let (tx, rx) = channel();

        let r = EqualReader {
            reader,
            size,
            last_read_signal: tx,
        };

        (r, rx)
    }
}

impl<R> Read for EqualReader<R>
where
    R: Read,
{
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.size == 0 {
            return Ok(0);
        }

        let buf = if buf.len() < self.size {
            buf
        } else {
            &mut buf[..self.size]
        };

        match self.reader.read(buf) {
            Ok(len) => {
                self.size -= len;
                Ok(len)
            }
            err @ Err(_) => err,
        }
    }
}

impl<R> Drop for EqualReader<R>
where
    R: Read,
{
    fn drop(&mut self) {
        let mut remaining_to_read = self.size;
        const DRAIN_CHUNK_LEN: usize = 8192;

        while remaining_to_read > 0 {
            let chunk_len = remaining_to_read.min(DRAIN_CHUNK_LEN);
            let mut buf = vec![0; chunk_len];

            match self.reader.read(&mut buf) {
                Err(e) => {
                    self.last_read_signal.send(Err(e)).ok();
                    break;
                }
                Ok(0) => {
                    self.last_read_signal.send(Ok(())).ok();
                    break;
                }
                Ok(other) => {
                    remaining_to_read -= other;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EqualReader;
    use std::io::Read;

    #[test]
    fn test_limit() {
        use std::io::Cursor;

        let mut org_reader = Cursor::new("hello world".to_string().into_bytes());

        {
            let (mut equal_reader, _) = EqualReader::new(org_reader.by_ref(), 5);

            let mut string = String::new();
            equal_reader.read_to_string(&mut string).unwrap();
            assert_eq!(string, "hello");
        }

        let mut string = String::new();
        org_reader.read_to_string(&mut string).unwrap();
        assert_eq!(string, " world");
    }

    #[test]
    fn test_not_enough() {
        use std::io::Cursor;

        let mut org_reader = Cursor::new("hello world".to_string().into_bytes());

        {
            let (mut equal_reader, _) = EqualReader::new(org_reader.by_ref(), 5);

            let mut vec = [0];
            equal_reader.read_exact(&mut vec).unwrap();
            assert_eq!(vec[0], b'h');
        }

        let mut string = String::new();
        org_reader.read_to_string(&mut string).unwrap();
        assert_eq!(string, " world");
    }

    #[test]
    fn test_drop_drains_large_size_in_bounded_chunks() {
        use std::cell::RefCell;
        use std::io::{self, Read};
        use std::rc::Rc;

        struct RecordingReader {
            buffer_sizes: Rc<RefCell<Vec<usize>>>,
        }

        impl Read for RecordingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.buffer_sizes.borrow_mut().push(buf.len());
                Ok(0)
            }
        }

        let buffer_sizes = Rc::new(RefCell::new(Vec::new()));
        let (equal_reader, signal) = EqualReader::new(
            RecordingReader {
                buffer_sizes: buffer_sizes.clone(),
            },
            usize::MAX,
        );

        drop(equal_reader);

        assert_eq!(*buffer_sizes.borrow(), vec![8192]);
        assert!(matches!(signal.recv().unwrap(), Ok(())));
    }

    #[test]
    fn test_drop_shrinks_final_chunk_and_reports_eof() {
        use std::cell::RefCell;
        use std::io::{self, Read};
        use std::rc::Rc;

        struct PartialReader {
            buffer_sizes: Rc<RefCell<Vec<usize>>>,
            reads: usize,
        }

        impl Read for PartialReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.buffer_sizes.borrow_mut().push(buf.len());

                let read_len = if self.reads < 2 { buf.len() } else { 0 };
                self.reads += 1;
                buf[..read_len].fill(0);
                Ok(read_len)
            }
        }

        let buffer_sizes = Rc::new(RefCell::new(Vec::new()));
        let (equal_reader, signal) = EqualReader::new(
            PartialReader {
                buffer_sizes: buffer_sizes.clone(),
                reads: 0,
            },
            20_000,
        );

        drop(equal_reader);

        assert_eq!(*buffer_sizes.borrow(), vec![8192, 8192, 3616]);
        assert!(matches!(signal.recv().unwrap(), Ok(())));
    }

    #[test]
    fn test_drop_reports_read_error() {
        use std::io::{self, Read};

        struct ErrorReader;

        impl Read for ErrorReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert_eq!(buf.len(), 8192);
                Err(io::Error::new(io::ErrorKind::Other, "read failed"))
            }
        }

        let (equal_reader, signal) = EqualReader::new(ErrorReader, usize::MAX);

        drop(equal_reader);

        assert!(signal.recv().unwrap().is_err());
    }
}
