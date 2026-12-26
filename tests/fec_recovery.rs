//! `decode_fec` has to recover the lost sound from the redundancy (LBRR) in the
//! next packet, for every kind of packet that can carry it (issue #52). It used to
//! read stereo packets as mono, to stop after the first 20 ms of 40 and 60 ms
//! frames, and to ignore the redundancy of packets with several frames.

use rusty_opus::repacketizer::Repacketizer;
use rusty_opus::{Application, Bandwidth, OpusDecoder, OpusEncoder, SignalType};
use std::f32::consts::TAU;

/// A voice-like sound: harmonics of a gliding pitch in syllables. The right side is
/// quieter.
fn sample(i: usize, side: usize) -> f32 {
    let t = i as f32 / 48000.0;
    let phase = TAU * (140.0 * t + 3.0 * (TAU * 1.3 * t).sin());
    let voice: f32 = (1..20).map(|h| (phase * h as f32).sin() / h as f32).sum();
    voice * 0.15 * (0.55 - 0.45 * (TAU * 3.0 * t).cos()) * [1.0, 0.6][side]
}

/// Encode 6 seconds with redundancy in frames of `ms`.
fn encode(ch: usize, bandwidth: Bandwidth, ms: usize) -> Vec<Vec<u8>> {
    let frame = 48 * ms;
    let mut enc = OpusEncoder::new(48000, ch, Application::Voip).unwrap();
    // More than this and a stereo fullband packet is CELT, which has no redundancy.
    let rate = if bandwidth == Bandwidth::Fullband {
        14_000
    } else {
        24_000
    };
    enc.bitrate_bps = rate * ch as i32;
    enc.signal_type = Some(SignalType::Voice);
    enc.force_bandwidth = Some(bandwidth);
    enc.use_inband_fec = true;
    enc.packet_loss_perc = 25;
    (0..6000 / ms)
        .map(|k| {
            let pcm: Vec<f32> = (k * frame..(k + 1) * frame)
                .flat_map(|i| (0..ch).map(move |side| sample(i, side)))
                .collect();
            let mut packet = vec![0; 1500];
            let n = enc.encode(&pcm, frame, &mut packet).unwrap();
            packet.truncate(n);
            packet
        })
        .collect()
}

/// Put every `n` packets into one.
fn merge(packets: &[Vec<u8>], n: usize) -> Vec<Vec<u8>> {
    packets
        .chunks_exact(n)
        .map(|frames| {
            let mut rp = Repacketizer::new();
            for f in frames {
                rp.cat(f).unwrap();
            }
            rp.out().unwrap()
        })
        .collect()
}

/// Lose every 7th packet. SNR in dB against a decoder that gets all of them: of the
/// last `ms` of the lost sound, which is what the redundancy covers, and of the
/// next packet.
fn snr(packets: &[Vec<u8>], packet_ms: usize, ms: usize, ch: usize, fec: bool) -> [f64; 2] {
    let size = 48 * packet_ms;
    let mut all = OpusDecoder::new(48000, ch).unwrap();
    let mut lossy = OpusDecoder::new(48000, ch).unwrap();
    let (mut a, mut b) = (vec![0f32; size * ch], vec![0f32; size * ch]);
    let mut sums = [(0f64, 0f64); 2];
    for (i, p) in packets.iter().enumerate() {
        assert_eq!(all.decode(p, size, &mut a).unwrap(), size);
        let lost = i % 7 == 4 && i + 1 < packets.len();
        let n = match (lost, fec) {
            (true, true) => lossy.decode_fec(&packets[i + 1], size, &mut b),
            (true, false) => lossy.decode(&[], size, &mut b),
            (false, _) => lossy.decode(p, size, &mut b),
        };
        assert_eq!(n.unwrap(), size);
        let skip = if lost { (packet_ms - ms) * 48 * ch } else { 0 };
        if lost || i % 7 == 5 {
            let s = &mut sums[i % 7 - 4];
            for (x, y) in a[skip..].iter().zip(&b[skip..]) {
                s.0 += f64::from(*x).powi(2);
                s.1 += f64::from(x - y).powi(2);
            }
        }
    }
    sums.map(|(s, n)| 10.0 * (s / n).log10())
}

#[test]
fn redundancy_recovers_every_kind_of_packet() {
    for coded in [1, 2] {
        for (bandwidth, ms, frames, config) in [
            (Bandwidth::Narrowband, 20, 1, 1),
            (Bandwidth::Wideband, 10, 1, 8),
            (Bandwidth::Wideband, 20, 1, 9),
            (Bandwidth::Wideband, 40, 1, 10),
            (Bandwidth::Wideband, 60, 1, 11),
            (Bandwidth::Fullband, 20, 1, 15),
            (Bandwidth::Wideband, 20, 2, 9),
            (Bandwidth::Wideband, 20, 3, 9),
        ] {
            let packets = merge(&encode(coded, bandwidth, ms), frames);
            for p in &packets {
                assert_eq!((p[0] >> 3, p[0] >> 2 & 1), (config, coded as u8 - 1));
            }
            for out in [1, 2] {
                let [plc, plc_next] = snr(&packets, ms * frames, ms, out, false);
                let [fec, fec_next] = snr(&packets, ms * frames, ms, out, true);
                let name = format!(
                    "config {config}, {coded} ch, {frames} x {ms} ms, to {out} ch: \
                     lost {plc:.1} -> {fec:.1} dB, next {plc_next:.1} -> {fec_next:.1} dB"
                );
                println!("{name}");
                assert!(fec > plc + 1.5 && fec_next > plc_next + 3.0, "{name}");
            }
        }
    }
}

/// The packet after the loss may be shorter or longer than what was lost.
#[test]
fn any_lost_duration_is_filled() {
    for ms in [10, 20, 40, 60] {
        let packets = encode(1, Bandwidth::Wideband, ms);
        for quarters in [1, 2, 4, 8, 12, 16, 24, 32, 40, 48] {
            let lost = quarters * 120;
            let mut dec = OpusDecoder::new(48000, 1).unwrap();
            let mut out = vec![0f32; 5760];
            for p in &packets[..80 / ms] {
                dec.decode(p, 5760, &mut out).unwrap();
            }
            let next = &packets[80 / ms];
            out.fill(f32::NAN);
            assert_eq!(dec.decode_fec(next, lost, &mut out).unwrap(), lost);
            for (k, part) in out[..lost].chunks(120).enumerate() {
                assert!(
                    part.iter().all(|x| x.is_finite()) && part.iter().any(|&x| x != 0.0),
                    "{ms} ms packets, {lost} samples lost: no sound in part {k}"
                );
            }
        }
    }
}

/// `decode_fec` has to prepare both output channels for the SILK rate of the packet.
/// The decoder used to panic on that packet with stereo output at 8 kHz if its
/// bandwidth was new.
#[test]
fn bandwidth_change_at_the_loss() {
    use Bandwidth::{Fullband, Mediumband, Narrowband, Wideband};
    for coded in [1, 2] {
        let streams = [Narrowband, Mediumband, Wideband, Fullband].map(|b| encode(coded, b, 20));
        for (a, b) in (0..4).flat_map(|a| (0..4).map(move |b| (a, b))) {
            for (fs, ch) in [8000, 12000, 16000, 24000, 48000]
                .into_iter()
                .flat_map(|fs| [(fs, 1), (fs, 2)])
            {
                let size = fs as usize / 50;
                let mut dec = OpusDecoder::new(fs, ch).unwrap();
                let mut out = vec![0f32; size * ch];
                for p in &streams[a][..20] {
                    dec.decode(p, size, &mut out).unwrap();
                }
                dec.decode_fec(&streams[b][21], size, &mut out).unwrap();
                for p in &streams[b][21..40] {
                    dec.decode(p, size, &mut out).unwrap();
                    assert!(out.iter().all(|x| x.is_finite()));
                }
            }
        }
    }
}
