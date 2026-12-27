//! State of the SILK decoder that a lost packet has to change or leave alone, as at
//! the end of `silk_Decode` in libopus: the gain index of every channel starts over,
//! and the flag for a missing side channel stays.

use rusty_opus::range_coder::RangeCoder;
use rusty_opus::silk::dec_api::SilkDecoder;
use rusty_opus::silk::decode_frame::FLAG_PACKET_LOST;
use rusty_opus::{Application, Bandwidth, OpusDecoder, OpusEncoder, SignalType};
use std::f32::consts::TAU;

const FRAME: usize = 960;

/// A voice-like sound: harmonics of a gliding pitch.
fn voice(i: usize) -> f32 {
    let t = i as f32 / 48000.0;
    let phase = TAU * (140.0 * t + 3.0 * (TAU * 1.3 * t).sin());
    (1..20).map(|h| (phase * h as f32).sin() / h as f32).sum()
}

/// Wideband SILK packets of 20 ms. `sound` returns both sides for a packet and a sample.
fn encode(ch: usize, packets: usize, sound: impl Fn(usize, usize) -> [f32; 2]) -> Vec<Vec<u8>> {
    let mut enc = OpusEncoder::new(48000, ch, Application::Voip).unwrap();
    enc.bitrate_bps = 24_000 * ch as i32;
    enc.signal_type = Some(SignalType::Voice);
    enc.force_bandwidth = Some(Bandwidth::Wideband);
    (0..packets)
        .map(|k| {
            let pcm: Vec<f32> = (k * FRAME..(k + 1) * FRAME)
                .flat_map(|i| sound(k, i).into_iter().take(ch))
                .collect();
            let mut packet = vec![0; 1500];
            let n = enc.encode(&pcm, FRAME, &mut packet).unwrap();
            packet.truncate(n);
            // SILK with wideband and 20 ms.
            assert_eq!(packet[0] >> 3, 9);
            packet
        })
        .collect()
}

/// The sound of each packet, with those in `lost` concealed.
fn decode(packets: &[Vec<u8>], ch: usize, lost: std::ops::Range<usize>) -> Vec<Vec<f32>> {
    let mut dec = OpusDecoder::new(48000, ch).unwrap();
    packets
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let mut out = vec![0f32; FRAME * ch];
            let p: &[u8] = if lost.contains(&k) { &[] } else { p };
            assert_eq!(dec.decode(p, FRAME, &mut out).unwrap(), FRAME);
            out
        })
        .collect()
}

fn level(sound: &[f32]) -> f64 {
    let power: f64 = sound.iter().map(|x| f64::from(*x).powi(2)).sum();
    10.0 * (power / sound.len() as f64).max(1e-12).log10()
}

/// A packet can lower the gain only by so much below the last one. After a loss the
/// last one can be far too high, and the sound used to come back up to 8 dB too loud.
#[test]
fn quiet_sound_after_a_loss_stays_quiet() {
    const QUIET: usize = 30;
    for ch in [1, 2] {
        let packets = encode(ch, 40, |k, i| {
            let gain = if k < QUIET { 0.25 } else { 0.0005 };
            [gain * voice(i), 0.6 * gain * voice(i)]
        });
        let all = decode(&packets, ch, 0..0);
        // The end of the concealed sound still rings at the start of the next packet.
        let half = FRAME * ch / 2;
        let louder: Vec<f64> = (2..=5)
            .map(|count| {
                let next = QUIET + count;
                let lossy = decode(&packets, ch, QUIET..next);
                level(&lossy[next][half..]) - level(&all[next][half..])
            })
            .collect();
        assert!(
            louder.iter().all(|x| x.abs() < 3.0),
            "{ch} channels, 2 to 5 packets lost: {louder:.1?} dB louder"
        );
    }
}

/// Without a side channel before the loss there is none to conceal. The first lost
/// frame used to clear the flag, and the second one brought back an old side.
#[test]
fn a_loss_keeps_the_flag_of_the_side_channel() {
    let mut out = [0i16; 960];
    for only_middle in [0, 1] {
        let mut dec = SilkDecoder::new();
        dec.init(16000, 2);
        dec.prev_decode_only_middle = only_middle;
        for _ in 0..3 {
            for ch in &mut dec.channel_state {
                ch.last_gain_index = 50;
            }
            let mut none = RangeCoder::new_decoder(&[]);
            let n = dec.decode(&mut none, &mut out, FLAG_PACKET_LOST, true, 20, 16000);
            assert_eq!(n, 320);
            assert_eq!(dec.prev_decode_only_middle, only_middle);
            assert_eq!(
                dec.channel_state.each_ref().map(|c| c.last_gain_index),
                [10; 2]
            );
            // Only a concealed channel counts its losses.
            assert_eq!(dec.channel_state[1].loss_cnt == 0, only_middle == 1);
        }
    }
}
