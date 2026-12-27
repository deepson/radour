// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Container, Encoding, Spec};
use crate::wave::{
    Endian, Format, WaveLayout,
    riff::{RIFF_GUID, WAVE_GUID},
};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

pub(super) struct Size {
    file: u64,
    data: u64,
    pub(super) rf64: bool,
    pub(super) pad: bool,
}

impl Spec {
    /// Exact byte count, including any RF64 ds64 chunk and final word padding.
    pub fn file_bytes(&self) -> io::Result<u64> {
        self.file_bytes_for(Container::Wav)
    }

    /// Exact byte count for this container. Invalid specs are rejected before I/O.
    pub fn file_bytes_for(&self, container: Container) -> io::Result<u64> {
        Ok(self.size(container)?.file)
    }

    /// Verify this writer's exact header, file length and final alignment byte,
    /// then return the independently parsed layout for reading back the PCM.
    /// The caller must still check samples and the result of WaveWriter::finish.
    pub fn verify_header(
        &self,
        container: Container,
        input: &mut (impl Read + Seek),
    ) -> io::Result<WaveLayout> {
        let size = self.size(container)?;
        let mut expected = Vec::new();
        self.header(&mut expected, container, &size);
        let mismatch = || {
            io::Error::new(
                ErrorKind::InvalidData,
                "Unexpected PCM export header or size",
            )
        };
        if input.seek(SeekFrom::End(0))? != size.file {
            return Err(mismatch());
        }
        input.rewind()?;
        let mut actual = vec![0; expected.len()];
        input.read_exact(&mut actual)?;
        if actual != expected {
            return Err(mismatch());
        }
        if size.pad {
            input.seek(SeekFrom::End(-1))?;
            if crate::wave::read::<1>(input)? != [0] {
                return Err(mismatch());
            }
        }
        let layout = WaveLayout::inspect(input)?;
        if layout.rate() != self.rate
            || layout.channels() != self.channels
            || layout.frames() != self.frames
            || layout.encoding() != self.encoding
            || layout.offset != expected.len() as u64
            || layout.time_reference(input)? != self.time_reference
        {
            return Err(mismatch());
        }
        Ok(layout)
    }

    pub(super) fn size(&self, container: Container) -> io::Result<Size> {
        let invalid = |message| io::Error::new(ErrorKind::InvalidInput, message);
        let format = Format::new(
            self.rate,
            u32::from(self.channels),
            self.encoding,
            if container == Container::Aiff {
                Endian::Big
            } else {
                Endian::Little
            },
        )
        .map_err(|_| invalid("Expected 1 to 64 channels and 8000 to 384000 Hz"))?;
        if self.frames == 0 {
            return Err(invalid("Expected a non-empty PCM export"));
        }
        if !matches!(self.encoding, Encoding::F32 | Encoding::I16 | Encoding::I24) {
            return Err(invalid("Expected Float32, PCM16 or PCM24"));
        }
        if self.encoding == Encoding::F32 && self.tpdf_seed.is_some() {
            return Err(invalid("TPDF dither requires integer PCM"));
        }
        if let Some(at) = self.time_reference {
            if container != Container::Wav {
                return Err(invalid("BWF TimeReference requires WAV or RF64"));
            }
            if at
                .checked_add(self.frames)
                .is_none_or(|end| end > i64::MAX as u64)
            {
                return Err(invalid("BWF export exceeds the session timeline"));
            }
        }
        let data = self
            .frames
            .checked_mul(format.stride() as u64)
            .ok_or(ErrorKind::FileTooLarge)?;
        let header = match (container, self.encoding) {
            (Container::Wav, Encoding::F32) => 58,
            (Container::Wav, _) => 44,
            (Container::Aiff, Encoding::F32) => 72,
            (Container::Aiff, _) => 54,
            (Container::Caf, _) => 68,
            (Container::Wave64, Encoding::F32) => 144,
            (Container::Wave64, _) => 104,
        } + if self.time_reference.is_some() {
            610
        } else {
            0
        };
        // Wave64 aligns the start of each chunk. Audio is always the last
        // chunk and ends at EOF. CAF has no alignment requirement.
        let pad = matches!(container, Container::Wav | Container::Aiff) && data & 1 != 0;
        let mut file = data
            .checked_add(header + u64::from(pad))
            .ok_or(ErrorKind::FileTooLarge)?;
        let large = file > u64::from(u32::MAX);
        if large && container == Container::Aiff {
            return Err(io::Error::new(
                ErrorKind::FileTooLarge,
                "AIFF and AIFC exports must be smaller than 4 GiB",
            ));
        }
        let rf64 = large && container == Container::Wav;
        file = file
            .checked_add(if rf64 { 36 } else { 0 })
            .filter(|&n| n <= i64::MAX as u64)
            .ok_or(ErrorKind::FileTooLarge)?;
        Ok(Size {
            file,
            data,
            rf64,
            pad,
        })
    }

    pub(super) fn header(&self, out: &mut Vec<u8>, container: Container, size: &Size) {
        match container {
            Container::Wav => self.wav(out, size),
            Container::Wave64 => self.wave64(out, size),
            Container::Aiff => self.aiff(out, size),
            Container::Caf => self.caf(out, size),
        }
        debug_assert_eq!(
            out.len() as u64 + size.data + u64::from(size.pad),
            size.file
        );
    }

    fn wave_format(&self, out: &mut Vec<u8>) {
        // Keep physical channel order. Do not infer speaker assignments.
        let float = self.encoding == Encoding::F32;
        let width = self.encoding.width() as u16;
        let alignment = self.channels * width;
        out.extend(if float { 3u16 } else { 1 }.to_le_bytes());
        out.extend(self.channels.to_le_bytes());
        out.extend(self.rate.to_le_bytes());
        out.extend((self.rate * u32::from(alignment)).to_le_bytes());
        out.extend(alignment.to_le_bytes());
        out.extend((8 * width).to_le_bytes());
        if float {
            out.extend(0u16.to_le_bytes());
        }
    }

    fn wav(&self, out: &mut Vec<u8>, size: &Size) {
        let len = size.file - 8;
        if size.rf64 {
            out.extend(b"RF64");
            out.extend(u32::MAX.to_le_bytes());
            out.extend(b"WAVEds64");
            out.extend(28u32.to_le_bytes());
            out.extend(len.to_le_bytes());
            out.extend(size.data.to_le_bytes());
            out.extend(self.frames.to_le_bytes());
            out.extend(0u32.to_le_bytes());
        } else {
            out.extend(b"RIFF");
            out.extend((len as u32).to_le_bytes());
            out.extend(b"WAVE");
        }
        let float = self.encoding == Encoding::F32;
        out.extend(b"fmt ");
        out.extend(if float { 18u32 } else { 16 }.to_le_bytes());
        self.wave_format(out);
        if float {
            out.extend(b"fact");
            out.extend(4u32.to_le_bytes());
            out.extend(u32::try_from(self.frames).unwrap_or(u32::MAX).to_le_bytes());
        }
        if let Some(at) = self.time_reference {
            let mut bext = [0u8; 602];
            bext[..13].copy_from_slice(b"Radour export");
            bext[256..262].copy_from_slice(b"Radour");
            bext[338..346].copy_from_slice(&at.to_le_bytes());
            out.extend(b"bext");
            out.extend((bext.len() as u32).to_le_bytes());
            out.extend(bext);
        }
        out.extend(b"data");
        out.extend(
            if size.rf64 {
                u32::MAX
            } else {
                size.data as u32
            }
            .to_le_bytes(),
        );
    }

    fn wave64(&self, out: &mut Vec<u8>, size: &Size) {
        // Each chunk length includes the 16-byte GUID and the size itself.
        out.extend(b"riff");
        out.extend(RIFF_GUID);
        out.extend(size.file.to_le_bytes());
        out.extend(b"wave");
        out.extend(WAVE_GUID);
        let float = self.encoding == Encoding::F32;
        out.extend(b"fmt ");
        out.extend(WAVE_GUID);
        out.extend(if float { 42u64 } else { 40 }.to_le_bytes());
        self.wave_format(out);
        if float {
            out.extend([0; 6]);
            out.extend(b"fact");
            out.extend(WAVE_GUID);
            out.extend(32u64.to_le_bytes());
            out.extend(self.frames.to_le_bytes());
        }
        out.extend(b"data");
        out.extend(WAVE_GUID);
        out.extend((size.data + 24).to_le_bytes());
    }

    fn aiff(&self, out: &mut Vec<u8>, size: &Size) {
        let float = self.encoding == Encoding::F32;
        out.extend(b"FORM");
        out.extend(((size.file - 8) as u32).to_be_bytes());
        if float {
            out.extend(b"AIFCFVER");
            out.extend(4u32.to_be_bytes());
            out.extend(0xa280_5140u32.to_be_bytes());
        } else {
            out.extend(b"AIFF");
        }
        out.extend(b"COMM");
        out.extend(if float { 24u32 } else { 18 }.to_be_bytes());
        out.extend(self.channels.to_be_bytes());
        out.extend((self.frames as u32).to_be_bytes());
        out.extend((8 * self.encoding.width() as u16).to_be_bytes());
        // Exact integer Hz in 80-bit extended format with explicit leading bit.
        let exponent = self.rate.ilog2();
        out.extend((16383 + exponent as u16).to_be_bytes());
        out.extend((u64::from(self.rate) << (63 - exponent)).to_be_bytes());
        if float {
            out.extend(b"fl32\0\0"); // Empty Pascal string plus alignment.
        }
        out.extend(b"SSND");
        out.extend(((size.data + 8) as u32).to_be_bytes());
        out.extend([0; 8]); // Offset and block size.
    }

    fn caf(&self, out: &mut Vec<u8>, size: &Size) {
        let width = self.encoding.width() as u32;
        out.extend(b"caff\0\x01\0\0desc");
        out.extend(32u64.to_be_bytes());
        out.extend(f64::from(self.rate).to_be_bytes());
        out.extend(b"lpcm");
        let flags = 2 | u32::from(self.encoding == Encoding::F32);
        out.extend(flags.to_be_bytes());
        out.extend((u32::from(self.channels) * width).to_be_bytes());
        out.extend(1u32.to_be_bytes());
        out.extend(u32::from(self.channels).to_be_bytes());
        out.extend((8 * width).to_be_bytes());
        out.extend(b"data");
        out.extend((size.data + 4).to_be_bytes());
        out.extend([0; 4]); // No edits.
    }
}
