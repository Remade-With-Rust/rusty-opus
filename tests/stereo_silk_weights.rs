//! The encoder codes only the mid channel in SILK. The weights that predict the side
//! from it have to be zero, so that both sides get the same sound.

use rusty_opus::range_coder::RangeCoder;
use rusty_opus::silk::decode_indices::{silk_stereo_decode_mid_only, silk_stereo_decode_pred};
use rusty_opus::silk::encode_indices::silk_encode_stereo;
use rusty_opus::{Application, OpusDecoder, OpusEncoder, SignalType};
use std::f32::consts::TAU;

/// A voice-like sound: harmonics of a gliding pitch.
fn voice(i: usize) -> f32 {
    let t = i as f32 / 48000.0;
    let phase = TAU * (140.0 * t + 3.0 * (TAU * 1.3 * t).sin());
    let sum: f32 = (1..20).map(|h| (phase * h as f32).sin() / h as f32).sum();
    0.15 * sum
}

fn energy(sound: impl Iterator<Item = f32>) -> f64 {
    sound.map(|x| f64::from(x).powi(2)).sum()
}

#[test]
fn the_weights_are_zero() {
    let mut enc = RangeCoder::new_encoder(100);
    silk_encode_stereo(&mut enc, 0, 0, 1);
    enc.done();
    let mut dec = RangeCoder::new_decoder(&enc.buf);
    assert_eq!(silk_stereo_decode_pred(&mut dec), [0, 0]);
    assert!(silk_stereo_decode_mid_only(&mut dec));
}

/// The right side used to be 12.4 dB louder than the left and in antiphase.
#[test]
fn the_same_sound_on_both_sides_stays_the_same() {
    // Bitrate, and whether the packets are hybrid.
    for (bitrate, hybrid) in [(12_000, false), (20_000, true)] {
        for ms in [20, 40, 60] {
            for fec in [false, true] {
                let frame = 48 * ms;
                let mut enc = OpusEncoder::new(48000, 2, Application::Voip).unwrap();
                enc.bitrate_bps = bitrate;
                enc.signal_type = Some(SignalType::Voice);
                enc.use_inband_fec = fec;
                enc.packet_loss_perc = if fec { 25 } else { 0 };
                let packets: Vec<Vec<u8>> = (0..3000 / ms)
                    .map(|k| {
                        let pcm: Vec<f32> = (k * frame..(k + 1) * frame)
                            .flat_map(|i| [voice(i); 2])
                            .collect();
                        let mut p = vec![0; 1500];
                        let n = enc.encode(&pcm, frame, &mut p).unwrap();
                        p.truncate(n);
                        p
                    })
                    .collect();

                let mut dec = OpusDecoder::new(48000, 2).unwrap();
                let mut sound = Vec::new();
                for (k, p) in packets.iter().enumerate() {
                    let config = p[0] >> 3;
                    assert_eq!((config < 12, config < 16), (!hybrid, true));
                    let mut out = vec![0f32; frame * 2];
                    // With FEC every 5th packet comes from the next one.
                    match packets.get(k + 1) {
                        Some(next) if fec && k % 5 == 4 => dec.decode_fec(next, frame, &mut out),
                        _ => dec.decode(p, frame, &mut out),
                    }
                    .unwrap();
                    sound.extend(out);
                }

                let left = energy(sound.iter().step_by(2).copied());
                let difference = energy(sound.chunks(2).map(|s| s[0] - s[1]));
                let input = energy((0..sound.len() / 2).map(voice));
                let what = format!("{bitrate} bit/s, {ms} ms, FEC {fec}");
                assert!(difference < 1e-3 * left, "{what}: {difference} of {left}");
                let level = 10.0 * (left / input).log10();
                assert!(level.abs() < 3.0, "{what}: {level:.1} dB");
            }
        }
    }
}
