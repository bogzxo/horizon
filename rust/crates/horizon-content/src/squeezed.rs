//! Files that take less room in the pack of a finished game and can still be read from anywhere in them.
//!
//! A squeezed file is cut into blocks of [`BLOCK`] bytes, and each of them is packed with Zstandard on its own. Behind the
//! blocks comes the length of each of them, and at the very end the length of the file and eight letters by which it is
//! known. So it can be written in one go, and a page of a mesh needs one or two blocks and not all that is before it.

use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use zstd::bulk::{Compressor, Decompressor};

/// As long as a page of a mesh.
pub const BLOCK: usize = 128 * 1024;
/// The last three are the version, as in the pack itself.
const MAGIC: &[u8; 8] = b"HZSQZ001";
/// Length of the file and letters.
const END: usize = 16;
/// Set in the length of a block that is there as it was, because it did not get smaller.
const PLAIN: u32 = 1 << 31;
/// Higher ones take many times as long for one percent.
const LEVEL: i32 = 12;
/// Blocks that are packed at a time.
const GROUP: usize = 64;

/// A file has to get smaller by this part to be worth the time it takes to read it.
fn is_worth_it(before: u64, after: u64) -> bool {
    after < before - before / 32
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a file of the game is damaged")
}

/// Fills `into` as far as `from` has bytes.
fn fill(from: &mut dyn Read, into: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < into.len() {
        match from.read(&mut into[filled..]) {
            Ok(0) => break,
            Ok(more) => filled += more,
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            Err(why) => return Err(why),
        }
    }
    Ok(filled)
}

fn pack(blocks: &[u8]) -> io::Result<Vec<(u32, Vec<u8>)>> {
    let all: Vec<&[u8]> = blocks.chunks(BLOCK).collect();
    let threads = std::thread::available_parallelism().map_or(2, |count| count.get().div_ceil(2)).min(all.len()).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = all
            .chunks(all.len().div_ceil(threads).max(1))
            .map(|part| {
                scope.spawn(move || {
                    let mut packer = Compressor::new(LEVEL)?;
                    let packed = part.iter().map(|block| {
                        let small = packer.compress(block)?;
                        Ok(match small.len() < block.len() {
                            true => (small.len() as u32, small),
                            false => (block.len() as u32 | PLAIN, block.to_vec()),
                        })
                    });
                    packed.collect::<io::Result<Vec<_>>>()
                })
            })
            .collect();
        let mut out = Vec::with_capacity(all.len());
        for worker in workers {
            out.extend(worker.join().map_err(|_| io::Error::other("a thread that packs files stopped"))??);
        }
        Ok(out)
    })
}

/// Writes all of `from` to `to` in the smaller form and says how long that is. `None` if the file hardly gets smaller, as
/// one that is packed already. Then what was written so far is of no use.
pub fn squeeze(from: &mut dyn Read, to: &mut dyn Write) -> io::Result<Option<u64>> {
    let mut blocks = vec![0; BLOCK * GROUP];
    let (mut table, mut before, mut after) = (Vec::new(), 0u64, 0u64);
    loop {
        let filled = fill(from, &mut blocks)?;
        for (length, block) in pack(&blocks[..filled])? {
            to.write_all(&block)?;
            after += block.len() as u64;
            table.extend(length.to_le_bytes());
        }
        before += filled as u64;
        if !is_worth_it(before, after + (table.len() + END) as u64) {
            return Ok(None);
        }
        if filled < blocks.len() {
            break;
        }
    }
    to.write_all(&table)?;
    to.write_all(&before.to_le_bytes())?;
    to.write_all(MAGIC)?;
    Ok(Some(after + (table.len() + END) as u64))
}

/// The block a thread has unpacked last. Pages of a mesh are read one after the other and don't begin where blocks do.
struct Last {
    of: (u64, usize),
    bytes: Vec<u8>,
    packed: Vec<u8>,
    unpacker: Option<Decompressor<'static>>,
}

thread_local! {
    static LAST: RefCell<Last> = const {
        RefCell::new(Last { of: (0, 0), bytes: Vec::new(), packed: Vec::new(), unpacker: None })
    };
}

/// A squeezed file that is read through `R`, which fills bytes from a place on.
pub struct Squeezed<R> {
    read: R,
    size: u64,
    /// Where each block begins, and at the end where the last one ends.
    starts: Vec<u64>,
    /// Which blocks are there as they were.
    plain: Vec<bool>,
    /// Another one for each open file.
    id: u64,
}

impl<R: Fn(u64, &mut [u8]) -> io::Result<()>> Squeezed<R> {
    /// The file that `read` has `length` bytes of. `Err` with `read` if it isn't squeezed.
    pub fn open(length: u64, read: R) -> io::Result<Result<Self, R>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut end = [0; END];
        if length < END as u64 {
            return Ok(Err(read));
        }
        read(length - END as u64, &mut end)?;
        if end[8..13] != MAGIC[..5] {
            return Ok(Err(read));
        }
        if &end[8..] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a file of the game was made for another version of it"));
        }
        let mut size = [0; 8];
        size.copy_from_slice(&end[..8]);
        let size = u64::from_le_bytes(size);
        let bytes = size.div_ceil(BLOCK as u64).checked_mul(4).ok_or_else(damaged)?;
        let at = (length - END as u64).checked_sub(bytes).ok_or_else(damaged)?;
        let mut table = vec![0; bytes as usize];
        read(at, &mut table)?;
        let (mut starts, mut plain, mut next) = (vec![0], Vec::new(), 0u64);
        for block in table.as_chunks::<4>().0 {
            let length = u32::from_le_bytes(*block);
            plain.push(length & PLAIN != 0);
            next += u64::from(length & !PLAIN);
            starts.push(next);
        }
        if next != at {
            return Err(damaged());
        }
        Ok(Ok(Self { read, size, starts, plain, id: NEXT.fetch_add(1, Ordering::Relaxed) }))
    }

    /// Bytes of the file as it was.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Fills `into` with the bytes from `at` on.
    pub fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        if at.checked_add(into.len() as u64).is_none_or(|end| end > self.size) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        LAST.with_borrow_mut(|last| {
            let mut done = 0;
            while done < into.len() {
                let now = at + done as u64;
                let (block, skip) = ((now / BLOCK as u64) as usize, (now % BLOCK as u64) as usize);
                let whole = (self.size - block as u64 * BLOCK as u64).min(BLOCK as u64) as usize;
                let part = (whole - skip).min(into.len() - done);
                let to = &mut into[done..done + part];
                if part == whole {
                    self.unpack(block, to, last)?;
                } else {
                    if last.of != (self.id, block) {
                        last.of = (0, 0);
                        let mut bytes = std::mem::take(&mut last.bytes);
                        bytes.resize(whole, 0);
                        let unpacked = self.unpack(block, &mut bytes, last);
                        last.bytes = bytes;
                        unpacked?;
                        last.of = (self.id, block);
                    }
                    to.copy_from_slice(&last.bytes[skip..skip + part]);
                }
                done += part;
            }
            Ok(())
        })
    }

    fn unpack(&self, block: usize, to: &mut [u8], last: &mut Last) -> io::Result<()> {
        let (start, end) = (self.starts[block], self.starts[block + 1]);
        if self.plain[block] {
            return if end - start == to.len() as u64 { (self.read)(start, to) } else { Err(damaged()) };
        }
        last.packed.resize((end - start) as usize, 0);
        (self.read)(start, &mut last.packed)?;
        if last.unpacker.is_none() {
            last.unpacker = Some(Decompressor::new()?);
        }
        let unpacked = last.unpacker.as_mut().map(|unpacker| unpacker.decompress_to_buffer(&last.packed, to));
        match unpacked {
            Some(Ok(length)) if length == to.len() => Ok(()),
            _ => Err(damaged()),
        }
    }
}

/// `bytes` as they were before they were squeezed. Those that never were come back as they are.
pub fn expand(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    let read = |at: u64, into: &mut [u8]| {
        let from = bytes.get(at as usize..).and_then(|rest| rest.get(..into.len())).ok_or_else(damaged)?;
        into.copy_from_slice(from);
        Ok(())
    };
    let whole = match Squeezed::open(bytes.len() as u64, read)? {
        Ok(file) => {
            // A damaged file may say any length, so there is no more room made for it than comes.
            let mut whole = Vec::new();
            while (whole.len() as u64) < file.size() {
                let (at, part) = (whole.len(), (file.size() - whole.len() as u64).min(BLOCK as u64) as usize);
                whole.resize(at + part, 0);
                file.read_at(at as u64, &mut whole[at..])?;
            }
            Some(whole)
        }
        Err(_) => None,
    };
    Ok(whole.unwrap_or(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text for a while, noise for a while, and an end in the middle of a block.
    fn file() -> Vec<u8> {
        let mut state = 7u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..BLOCK * 5 + 777).map(|at| if (BLOCK..BLOCK * 2).contains(&at) { noise() } else { (at / 9) as u8 }).collect()
    }

    fn squeezed(bytes: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let length = squeeze(&mut &bytes[..], &mut out).unwrap()?;
        assert_eq!(length, out.len() as u64);
        Some(out)
    }

    #[test]
    fn any_part_of_a_squeezed_file_can_be_read() {
        let file = file();
        let small = squeezed(&file).unwrap();
        assert!(small.len() < BLOCK * 2, "{}", small.len());
        assert_eq!(expand(small.clone()).unwrap(), file);
        let read = |at: u64, into: &mut [u8]| {
            into.copy_from_slice(&small[at as usize..][..into.len()]);
            Ok(())
        };
        let Ok(open) = Squeezed::open(small.len() as u64, read).unwrap() else { panic!("it is squeezed") };
        assert_eq!(open.size(), file.len() as u64);
        let block = BLOCK as u64;
        for (at, length) in [(0, 1), (5, 100), (block - 3, 6), (block, BLOCK), (block + 9, BLOCK * 3), (block * 5, 777), (3, 0)] {
            let mut part = vec![0; length];
            open.read_at(at, &mut part).unwrap();
            assert!(part == file[at as usize..][..length], "{length} bytes from {at}");
        }
        assert!(open.read_at(file.len() as u64 - 1, &mut [0; 2]).is_err());
    }

    #[test]
    fn what_hardly_gets_smaller_stays_as_it_is() {
        let file = file();
        assert!(squeezed(&file[BLOCK..BLOCK * 2]).is_none());
        assert!(squeezed(&[]).is_none());
        assert_eq!(expand(file.clone()).unwrap(), file);
        assert_eq!(expand(vec![1, 2]).unwrap(), [1, 2]);
    }

    #[test]
    fn damaged_files_are_refused() {
        let small = squeezed(&file()).unwrap();
        let mut table = small.clone();
        let at = table.len() - END - 2;
        table[at] ^= 1;
        assert!(expand(table).is_err());
        let mut length = small.clone();
        let at = length.len() - END;
        length[at + 5] = 200;
        assert!(expand(length).is_err());
        let mut block = small;
        block[40] ^= 0xff;
        let _ = expand(block);
    }
}
