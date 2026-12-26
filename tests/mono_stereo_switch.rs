//! A stream may switch between mono and stereo packets, and the output may have
//! either channel count. One decoder state has to run through all of it, as in
//! libopus. A second decoder for "the other" packets misses every packet the first
//! one takes, so its overlap, energies and SILK history are stale at each switch
//! (issue #50: RFC 8251 vectors 02, 04 and 07-10 failed with mono output).

use rusty_opus::{Application, Bandwidth, OpusDecoder, OpusEncoder, SignalType};

const FRAMES: usize = 200;
const FRAME: usize = 960; // 20 ms at 48 kHz

/// The left or right channel of a sound whose sides differ.
fn sample(i: usize, side: usize) -> f32 {
    let t = i as f32 / 48000.0;
    let common = 0.2 * (t * 1382.0).sin() + 0.1 * (t * 4147.0 + (t * 19.0).sin()).sin();
    common + [0.05, -0.02][side] * (t * 2513.0).sin()
}

/// Encode the sound as `ch` channels; mono is the average of both sides.
fn encode(app: Application, rate: i32, bandwidth: Bandwidth, ch: usize) -> Vec<Vec<u8>> {
    let mut enc = OpusEncoder::new(48000, ch, app).unwrap();
    enc.bitrate_bps = rate;
    enc.force_bandwidth = Some(bandwidth);
    enc.signal_type = Some(match app {
        Application::Voip => SignalType::Voice,
        _ => SignalType::Music,
    });
    (0..FRAMES)
        .map(|k| {
            let mut pcm = Vec::with_capacity(FRAME * ch);
            for i in k * FRAME..(k + 1) * FRAME {
                let (l, r) = (sample(i, 0), sample(i, 1));
                if ch == 2 {
                    pcm.extend([l, r]);
                } else {
                    pcm.push(0.5 * (l + r));
                }
            }
            let mut packet = vec![0u8; 1500];
            let n = enc.encode(&pcm, FRAME, &mut packet).unwrap();
            packet.truncate(n);
            packet
        })
        .collect()
}

/// SNR in dB of mono output against stereo output averaged afterwards.
fn mono_against_stereo(packets: &[Vec<u8>], fs: i32) -> f64 {
    let frame = fs as usize / 50;
    let mut mono = OpusDecoder::new(fs, 1).unwrap();
    let mut stereo = OpusDecoder::new(fs, 2).unwrap();
    let (mut m, mut s) = (vec![0.0f32; frame], vec![0.0f32; frame * 2]);
    let (mut signal, mut noise) = (0.0f64, 0.0f64);
    for packet in packets {
        assert_eq!(mono.decode(packet, frame, &mut m).unwrap(), frame);
        assert_eq!(stereo.decode(packet, frame, &mut s).unwrap(), frame);
        assert_eq!(mono.last_range, stereo.last_range);
        for (a, lr) in m.iter().zip(s.chunks_exact(2)) {
            let b = 0.5 * (lr[0] + lr[1]);
            signal += f64::from(b).powi(2);
            noise += f64::from(a - b).powi(2);
        }
    }
    10.0 * (signal / noise.max(1e-30)).log10()
}

#[test]
fn mono_output_follows_mono_stereo_switches() {
    // CELT differs by rounding only. SILK renders the mid channel instead of
    // averaging both sides after the resampler.
    for (name, app, rate, bandwidth, toc, limit) in [
        (
            "CELT",
            Application::Audio,
            96_000,
            Bandwidth::Fullband,
            16..32,
            90.0,
        ),
        (
            "hybrid",
            Application::Voip,
            24_000,
            Bandwidth::Fullband,
            12..16,
            60.0,
        ),
        (
            "SILK",
            Application::Voip,
            16_000,
            Bandwidth::Wideband,
            0..12,
            60.0,
        ),
    ] {
        let coded = [1, 2].map(|ch| encode(app, rate, bandwidth, ch));
        for (packets, stereo) in coded.iter().zip([0, 1]) {
            for p in packets {
                assert!(toc.contains(&(p[0] >> 3)), "{name}: config {}", p[0] >> 3);
                assert_eq!(p[0] >> 2 & 1, stereo, "{name}");
            }
        }
        let mixed: Vec<_> = (0..FRAMES).map(|k| coded[k / 10 % 2][k].clone()).collect();
        for fs in [8000, 12000, 16000, 24000, 48000] {
            for (kind, packets) in [
                ("mono", &coded[0]),
                ("stereo", &coded[1]),
                ("switching", &mixed),
            ] {
                let snr = mono_against_stereo(packets, fs);
                println!("{name} {kind} packets at {fs} Hz: {snr:.1} dB");
                assert!(snr > limit, "{name} {kind} packets at {fs} Hz: {snr:.1} dB");
            }
        }
    }
}
