//! Bounded mono Ogg Opus notes, always inside encrypted chat attachments.
use super::{AudioEngine, lock};
use ogg::{PacketReader, PacketWriteEndInfo::*, PacketWriter};
use opusic_sys::*;
use std::io::Cursor;
use std::sync::atomic::Ordering;
pub const MAX: usize = 48_000 * 90;
const STEP: usize = 960;

impl AudioEngine {
    pub fn record_note(&self) -> bool {
        let mut note = lock(&self.inner.note);
        if self.inner.in_call.load(Ordering::Acquire) || note.is_some() {
            return false;
        }
        *note = Some(Vec::with_capacity(48000));
        drop(note);
        self.ensure_threads();
        true
    }
    pub fn note_progress(&self) -> Option<(usize, f32)> {
        let note = lock(&self.inner.note);
        let v = note.as_ref()?;
        Some((v.len(), v.iter().rev().take(4800).fold(0f32, |a, s| a.max(s.abs()))))
    }
    pub fn finish_note(&self) -> Option<Vec<f32>> {
        lock(&self.inner.note).take()
    }
}

struct Encoder(*mut OpusEncoder);
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { opus_encoder_destroy(self.0) }
    }
}
struct Decoder(*mut OpusDecoder);
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { opus_decoder_destroy(self.0) }
    }
}

pub fn encode(samples: &[f32]) -> Option<Vec<u8>> {
    if !(STEP..=MAX).contains(&samples.len()) {
        return None;
    }
    let mut error = 0;
    let ptr = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &mut error) };
    if ptr.is_null() {
        return None;
    }
    let enc = Encoder(ptr);
    let mut skip = 0i32;
    if unsafe { opus_encoder_ctl(ptr, OPUS_GET_LOOKAHEAD_REQUEST, &raw mut skip) } != 0 {
        return None;
    }
    let mut ogg = PacketWriter::new(Vec::new());
    let mut header = b"OpusHead\x01\x01".to_vec();
    header.extend_from_slice(&u16::try_from(skip).ok()?.to_le_bytes());
    header.extend_from_slice(&48000u32.to_le_bytes());
    header.extend_from_slice(&[0; 3]);
    ogg.write_packet(header, 1, EndPage, 0).ok()?;
    ogg.write_packet(b"OpusTags\x06\0\0\0Sivryn\0\0\0\0".to_vec(), 1, EndPage, 0).ok()?;
    let end = samples.len() + skip as usize;
    for offset in (0..end).step_by(STEP) {
        let mut chunk = [0f32; STEP];
        if let Some(part) = samples.get(offset..samples.len().min(offset + STEP)) {
            chunk[..part.len()].copy_from_slice(part);
        }
        let mut packet = vec![0; 1500];
        // SAFETY: one mono 20 ms frame, non-null live codec and exact output capacity.
        let len =
            unsafe { opus_encode_float(enc.0, chunk.as_ptr(), STEP as i32, packet.as_mut_ptr(), packet.len() as i32) };
        if len <= 0 {
            return None;
        }
        packet.truncate(len as usize);
        let flag = if offset + STEP >= end {
            EndStream
        } else if (offset / STEP) % 50 == 49 {
            EndPage
        } else {
            NormalPacket
        };
        ogg.write_packet(packet, 1, flag, (offset + STEP).min(end) as u64).ok()?;
    }
    Some(ogg.into_inner())
}

pub fn decode(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut ogg = PacketReader::new(Cursor::new(bytes));
    let head = ogg.read_packet_expected().ok()?;
    if head.data.len() != 19 || !head.data.starts_with(b"OpusHead\x01\x01") || head.data[18] != 0 {
        return None;
    }
    let skip = u16::from_le_bytes([head.data[10], head.data[11]]) as usize;
    if !ogg.read_packet_expected().ok()?.data.starts_with(b"OpusTags") {
        return None;
    }
    let mut error = 0;
    let ptr = unsafe { opus_decoder_create(48000, 1, &mut error) };
    if ptr.is_null() {
        return None;
    }
    let d = Decoder(ptr);
    let mut pcm = Vec::new();
    let mut block = [0f32; 5760];
    while pcm.len() <= MAX + skip {
        let packet = ogg.read_packet_expected().ok()?;
        if packet.stream_serial() != head.stream_serial() || !(1..=1500).contains(&packet.data.len()) {
            return None;
        }
        // SAFETY: the decoder is mono and output space is 120 ms at 48 kHz.
        let n = unsafe {
            opus_decode_float(d.0, packet.data.as_ptr(), packet.data.len() as i32, block.as_mut_ptr(), 5760, 0)
        };
        if n <= 0 {
            return None;
        }
        pcm.extend_from_slice(&block[..n as usize]);
        if packet.last_in_stream() {
            let end = usize::try_from(packet.absgp_page()).ok()?;
            if end <= skip || end > MAX + skip {
                return None;
            }
            return Some(pcm.get(skip..end)?.to_vec());
        }
    }
    None
}

#[test]
fn round_trip_and_bounds() {
    let pcm = (0..49001).map(|i| ((i % 100) as f32 - 50.) / 200.).collect::<Vec<_>>();
    let data = encode(&pcm).unwrap();
    let result = decode(&data).unwrap();
    assert_eq!(result.len(), pcm.len());
    assert!(result.iter().any(|s| s.abs() > 0.03));
    assert!(decode(&data[..data.len() / 2]).is_none());
    assert!(decode(&[0; 100]).is_none());
    assert!(encode(&[]).is_none());
}
