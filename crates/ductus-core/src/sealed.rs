//! A stream sealed with the engine's key (`DUCTUS_SECRET_KEY`), for files that hold what the
//! database does (`ductus export`, 1.1.8): ChaCha20-Poly1305 in chunks of up to 64 KiB, as the
//! STREAM construction (Hoang, Reyhanitabar, Rogaway, Vizár 2015) lays them out. Each chunk's
//! nonce is a random 7-byte prefix, the chunk's number (4 bytes) and a last-chunk flag, so a
//! chunk can't be moved, dropped or repeated, and a file cut after any chunk is refused: the last
//! one says it's the last. Everything is bound to `context` (the file's plain first line), so that
//! line can't be swapped for another file's either.
//!
//! On disk each chunk is its sealed length (4 bytes, big-endian), then the sealed bytes.

use crate::secrets::{cipher, random};
use anyhow::{Result, anyhow};
use chacha20poly1305::ChaCha20Poly1305;
use chacha20poly1305::aead::{Aead, Payload};
use std::io::{self, Read, Write};

/// Plain bytes per chunk.
pub const CHUNK: usize = 64 * 1024;
/// What sealing adds to each chunk (the tag).
const TAG: usize = 16;

/// A new random nonce prefix for one stream.
pub fn new_prefix() -> [u8; 7] {
    random::<7>()
}

fn nonce(prefix: &[u8; 7], counter: u32, last: bool) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..7].copy_from_slice(prefix);
    n[7..11].copy_from_slice(&counter.to_be_bytes());
    n[11] = last as u8;
    n
}

/// Writes a sealed stream into `inner`. `finish` writes the last chunk: a stream dropped without
/// it reads as cut short.
pub struct SealWriter<W: Write> {
    inner: W,
    cipher: ChaCha20Poly1305,
    prefix: [u8; 7],
    context: Vec<u8>,
    counter: u32,
    buffer: Vec<u8>,
}

impl<W: Write> SealWriter<W> {
    /// `key`: base64, `DUCTUS_SECRET_KEY`'s form.
    pub fn new(inner: W, key: &str, prefix: [u8; 7], context: &[u8]) -> Result<Self> {
        Ok(Self {
            inner,
            cipher: cipher(key)?,
            prefix,
            context: context.to_vec(),
            counter: 0,
            buffer: Vec::with_capacity(CHUNK),
        })
    }

    fn seal(&mut self, last: bool) -> io::Result<()> {
        let nonce = nonce(&self.prefix, self.counter, last);
        let sealed = self
            .cipher
            .encrypt(&nonce.into(), Payload { msg: &self.buffer, aad: &self.context })
            .map_err(|_| io::Error::other("sealing failed"))?;
        self.inner.write_all(&(sealed.len() as u32).to_be_bytes())?;
        self.inner.write_all(&sealed)?;
        self.buffer.clear();
        self.counter = self.counter.checked_add(1).ok_or_else(|| io::Error::other("the stream is too long to seal"))?;
        Ok(())
    }

    /// Seal what's left as the last chunk, and give back the writer.
    pub fn finish(mut self) -> io::Result<W> {
        self.seal(true)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for SealWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // A full chunk is sealed only once more comes: the last one must be the one `finish` seals.
        if self.buffer.len() == CHUNK && !data.is_empty() {
            self.seal(false)?;
        }
        let take = (CHUNK - self.buffer.len()).min(data.len());
        self.buffer.extend_from_slice(&data[..take]);
        Ok(take)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Reads a stream `SealWriter` wrote, refusing one that was changed, cut short, or sealed with
/// another key or for another `context`.
pub struct SealReader<R: Read> {
    inner: R,
    cipher: ChaCha20Poly1305,
    prefix: [u8; 7],
    context: Vec<u8>,
    counter: u32,
    plain: Vec<u8>,
    at: usize,
    ended: bool,
}

impl<R: Read> SealReader<R> {
    pub fn new(inner: R, key: &str, prefix: [u8; 7], context: &[u8]) -> Result<Self> {
        Ok(Self {
            inner,
            cipher: cipher(key)?,
            prefix,
            context: context.to_vec(),
            counter: 0,
            plain: Vec::new(),
            at: 0,
            ended: false,
        })
    }

    /// Read and open the next chunk; false once the last one was read.
    fn next(&mut self) -> io::Result<bool> {
        if self.ended {
            return Ok(false);
        }
        let mut length = [0u8; 4];
        match self.inner.read_exact(&mut length) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the file was cut short (its last part is missing)",
                ));
            }
            Err(e) => return Err(e),
        }
        let length = u32::from_be_bytes(length) as usize;
        if !(TAG..=CHUNK + TAG).contains(&length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the file is damaged (a part's length is impossible)",
            ));
        }
        let mut sealed = vec![0u8; length];
        self.inner.read_exact(&mut sealed).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "the file was cut short (in the middle of a part)")
        })?;
        let open = |last: bool| {
            self.cipher
                .decrypt(&nonce(&self.prefix, self.counter, last).into(), Payload { msg: &sealed, aad: &self.context })
        };
        let (plain, last) = match open(false) {
            Ok(p) => (p, false),
            Err(_) => match open(true) {
                Ok(p) => (p, true),
                Err(_) => {
                    let what = if self.counter == 0 {
                        "it doesn't open with this DUCTUS_SECRET_KEY (it was sealed with another one), or it was changed"
                    } else {
                        "it was changed after it was written (a part doesn't open where it is)"
                    };
                    return Err(io::Error::new(io::ErrorKind::InvalidData, what));
                }
            },
        };
        self.counter += 1;
        self.plain = plain;
        self.at = 0;
        if last {
            self.ended = true;
            let mut more = [0u8; 1];
            if self.inner.read(&mut more)? != 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "the file has more after its last part"));
            }
        }
        Ok(true)
    }
}

impl<R: Read> Read for SealReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at == self.plain.len() {
            if !self.next()? {
                return Ok(0);
            }
        }
        let n = out.len().min(self.plain.len() - self.at);
        out[..n].copy_from_slice(&self.plain[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// A key's check for a person: does it read as `DUCTUS_SECRET_KEY` should.
pub fn check_key(key: &str) -> Result<()> {
    cipher(key).map(|_| ()).map_err(|e| anyhow!("DUCTUS_SECRET_KEY: {e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> String {
        crate::secrets::generate_key()
    }

    fn sealed(key: &str, prefix: [u8; 7], data: &[u8]) -> Vec<u8> {
        let mut w = SealWriter::new(Vec::new(), key, prefix, b"header").unwrap();
        w.write_all(data).unwrap();
        w.finish().unwrap()
    }

    fn opened(key: &str, prefix: [u8; 7], context: &[u8], file: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        SealReader::new(file, key, prefix, context).unwrap().read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn opens_what_it_sealed_at_every_size_around_a_chunk() {
        let (k, p) = (key(), new_prefix());
        for size in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 7] {
            let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let file = sealed(&k, p, &data);
            assert_eq!(opened(&k, p, b"header", &file).unwrap(), data, "size {size}");
        }
    }

    #[test]
    fn refuses_a_file_cut_changed_reordered_or_under_another_key() {
        let (k, p) = (key(), new_prefix());
        let data: Vec<u8> = (0..3 * CHUNK + 10).map(|i| (i % 7) as u8).collect();
        let file = sealed(&k, p, &data);
        let chunk = 4 + CHUNK + TAG;

        // Cut after a whole chunk: the last one is missing.
        let e = opened(&k, p, b"header", &file[..chunk]).unwrap_err();
        assert!(e.to_string().contains("cut short"), "{e}");
        // Cut inside one.
        let e = opened(&k, p, b"header", &file[..chunk + 100]).unwrap_err();
        assert!(e.to_string().contains("cut short"), "{e}");
        // A byte changed.
        let mut changed = file.clone();
        changed[chunk + 50] ^= 1;
        let e = opened(&k, p, b"header", &changed).unwrap_err();
        assert!(e.to_string().contains("changed"), "{e}");
        // Two chunks swapped.
        let mut swapped = file[chunk..2 * chunk].to_vec();
        swapped.extend_from_slice(&file[..chunk]);
        swapped.extend_from_slice(&file[2 * chunk..]);
        assert!(opened(&k, p, b"header", &swapped).is_err());
        // Another key, another header.
        let e = opened(&key(), p, b"header", &file).unwrap_err();
        assert!(e.to_string().contains("another one"), "{e}");
        assert!(opened(&k, p, b"another header", &file).is_err());
        // More after the end.
        let mut longer = file.clone();
        longer.push(0);
        let e = opened(&k, p, b"header", &longer).unwrap_err();
        assert!(e.to_string().contains("more after"), "{e}");
    }
}
