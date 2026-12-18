use rsmpeg::avcodec::AVPacket;
use rsmpeg::ffi;

use crate::error::{EngineError, Result};
use crate::replay::packet_data;

const MAX_SLACK_FACTOR: usize = 2;

// Quick Sync sizes every packet for the worst case: https://github.com/FFmpeg/FFmpeg/blob/n8.1/libavcodec/qsvenc.c
pub(crate) fn fit_packet(packet: AVPacket) -> Result<AVPacket> {
    let content = packet_data(&packet);
    if capacity(&packet) <= largest_kept_capacity(content.len()) {
        return Ok(packet);
    }
    let mut fitted = AVPacket::new();
    // SAFETY: `fitted` is a fresh packet, and `packet.size` is the size of a valid packet.
    let allocated = unsafe { ffi::av_new_packet(fitted.as_mut_ptr(), packet.size) };
    if allocated < 0 {
        return Err(copy_failed("av_new_packet", allocated, &packet));
    }
    // SAFETY: the allocation succeeded, so `fitted.data` holds `content.len()` separate writable bytes.
    unsafe { std::ptr::copy_nonoverlapping(content.as_ptr(), fitted.data, content.len()) };
    // SAFETY: both packets are valid and distinct for the duration of the call.
    let copied = unsafe { ffi::av_packet_copy_props(fitted.as_mut_ptr(), packet.as_ptr()) };
    if copied < 0 {
        return Err(copy_failed("av_packet_copy_props", copied, &packet));
    }
    Ok(fitted)
}

fn largest_kept_capacity(content: usize) -> usize {
    (content + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize) * MAX_SLACK_FACTOR
}

fn capacity(packet: &AVPacket) -> usize {
    // SAFETY: `buf` is null or a valid buffer reference owned by the packet.
    unsafe { packet.buf.as_ref() }.map_or(0, |buffer| buffer.size)
}

fn copy_failed(step: &str, status: i32, packet: &AVPacket) -> EngineError {
    tracing::error!(
        step,
        status,
        size = packet.size,
        capacity = capacity(packet),
        "copie d'un paquet vidéo impossible"
    );
    EngineError::Encoder("impossible de copier une image encodée".into())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const PADDING: usize = ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;

    pub(in crate::encode) fn is_fitted(packet: &AVPacket) -> bool {
        capacity(packet) <= largest_kept_capacity(packet_data(packet).len())
    }

    fn packet_in(buffer_capacity: usize, content: &[u8]) -> AVPacket {
        let mut packet = AVPacket::new();
        // SAFETY: the packet is fresh, and `content` is shorter than the allocated capacity.
        unsafe {
            let allocated = (buffer_capacity - PADDING) as i32;
            assert_eq!(ffi::av_new_packet(packet.as_mut_ptr(), allocated), 0);
            std::ptr::copy_nonoverlapping(content.as_ptr(), packet.data, content.len());
            ffi::av_shrink_packet(packet.as_mut_ptr(), content.len() as i32);
        }
        packet.set_pts(120);
        packet.set_dts(118);
        packet.set_duration(1);
        packet.set_flags(ffi::AV_PKT_FLAG_KEY as i32);
        assert_eq!(capacity(&packet), buffer_capacity);
        packet
    }

    #[test]
    fn a_packet_is_copied_only_above_twice_its_size() {
        for size in [1, 1_000, 91_000] {
            let content: Vec<u8> = (0..size).map(|value| value as u8).collect();
            let limit = 2 * (size + PADDING);
            for (buffer_capacity, copied) in [
                (size + PADDING, false),
                (limit, false),
                (limit + 1, true),
                (6_300_000, true),
            ] {
                let packet = packet_in(buffer_capacity, &content);
                let data = packet.data;

                let fitted = fit_packet(packet).expect("fitted packet");

                assert_eq!(fitted.data != data, copied, "{size} in {buffer_capacity}");
                assert!(capacity(&fitted) <= limit, "{size} in {buffer_capacity}");
                assert_eq!(packet_data(&fitted), content);
            }
        }
    }

    #[test]
    fn a_copied_packet_keeps_its_timing_and_keyframe_flag() {
        let fitted = fit_packet(packet_in(6_300_000, b"keyframe")).expect("fitted packet");

        assert_eq!((fitted.pts, fitted.dts, fitted.duration), (120, 118, 1));
        assert_ne!(fitted.flags & ffi::AV_PKT_FLAG_KEY as i32, 0);
    }
}
