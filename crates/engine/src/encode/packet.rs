use rsmpeg::avcodec::AVPacket;
use rsmpeg::ffi;

use crate::error::{EngineError, Result};
use crate::replay::packet_data;

const MAX_SLACK_FACTOR: usize = 2;

// Quick Sync sizes every packet for the worst case: https://github.com/FFmpeg/FFmpeg/blob/n8.1/libavcodec/qsvenc.c
pub(crate) fn fit_packet(packet: AVPacket) -> Result<AVPacket> {
    let content = packet_data(&packet);
    let needed = content.len() + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
    if capacity(&packet) <= needed * MAX_SLACK_FACTOR {
        return Ok(packet);
    }
    let mut fitted = AVPacket::new();
    // SAFETY: `fitted` is a fresh packet; once allocated it holds `packet.size` writable bytes
    // that cannot overlap `content`, and both packets stay valid during the calls.
    let status = unsafe {
        let status = ffi::av_new_packet(fitted.as_mut_ptr(), packet.size);
        if status < 0 {
            status
        } else {
            std::ptr::copy_nonoverlapping(content.as_ptr(), fitted.data, content.len());
            ffi::av_packet_copy_props(fitted.as_mut_ptr(), packet.as_ptr())
        }
    };
    if status < 0 {
        return Err(EngineError::Encoder(
            "mémoire insuffisante pour copier un paquet".into(),
        ));
    }
    Ok(fitted)
}

fn capacity(packet: &AVPacket) -> usize {
    // SAFETY: `buf` is null or a valid buffer reference owned by the packet.
    unsafe { packet.buf.as_ref() }.map_or(0, |buffer| buffer.size)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPACITY: i32 = 6_300_000;

    fn oversized(content: &[u8]) -> AVPacket {
        let mut packet = AVPacket::new();
        // SAFETY: the packet is fresh, and `content` is shorter than the allocated capacity.
        unsafe {
            assert_eq!(ffi::av_new_packet(packet.as_mut_ptr(), CAPACITY), 0);
            std::ptr::copy_nonoverlapping(content.as_ptr(), packet.data, content.len());
            ffi::av_shrink_packet(packet.as_mut_ptr(), content.len() as i32);
        }
        packet.set_pts(120);
        packet.set_dts(118);
        packet.set_duration(1);
        packet.set_flags(ffi::AV_PKT_FLAG_KEY as i32);
        packet
    }

    #[test]
    fn a_small_packet_releases_the_oversized_buffer_of_the_encoder() {
        let content: Vec<u8> = (0..40_000u32).map(|value| value as u8).collect();
        let packet = oversized(&content);
        assert!(capacity(&packet) >= CAPACITY as usize);

        let fitted = fit_packet(packet).expect("fitted packet");

        assert!(capacity(&fitted) < 50_000, "{} octets", capacity(&fitted));
        assert_eq!(packet_data(&fitted), content);
        assert_eq!((fitted.pts, fitted.dts, fitted.duration), (120, 118, 1));
        assert_ne!(fitted.flags & ffi::AV_PKT_FLAG_KEY as i32, 0);
    }

    #[test]
    fn a_packet_that_fills_its_buffer_is_not_copied() {
        let content = vec![7u8; CAPACITY as usize - 1_000];
        let packet = oversized(&content);
        let data = packet.data;

        let fitted = fit_packet(packet).expect("fitted packet");

        assert_eq!(fitted.data, data);
    }
}
